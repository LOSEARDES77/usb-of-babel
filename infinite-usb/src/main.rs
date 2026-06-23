#![no_std]
#![no_main]

mod usb;

use core::future::Future;
use core::pin::pin;
use core::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

use babel_mtp::Responder;
use embassy_futures::join::join;
use embassy_usb::{Builder, Config as UsbConfig};
use esp_hal::interrupt::{self, Priority};
use esp_hal::otg_fs::asynch::{Config as OtgConfig, Driver as OtgDriver};
use esp_hal::otg_fs::Usb;
use esp_hal::peripherals::Interrupt;
use usb::MtpClass;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    esp_hal::system::software_reset()
}
esp_bootloader_esp_idf::esp_app_desc!();

// Minimal spin executor. The USB-OTG driver is interrupt-driven, so re-polling
// in a tight loop makes progress as the ISR services the FIFOs. We avoid the
// embassy executor because its published `esp-hal-embassy` releases require an
// esp-hal feature that was removed in esp-hal 1.1.x.
static NOOP_VTABLE: RawWakerVTable = RawWakerVTable::new(|_| NOOP_RAW, |_| {}, |_| {}, |_| {});
const NOOP_RAW: RawWaker = RawWaker::new(core::ptr::null(), &NOOP_VTABLE);

fn block_on<F: Future>(fut: F) -> F::Output {
    let mut fut = pin!(fut);
    let waker = unsafe { Waker::from_raw(NOOP_RAW) };
    let mut cx = Context::from_waker(&waker);
    loop {
        if let Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
            return v;
        }
    }
}

#[esp_hal::main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default());

    // MTP datasets (e.g. the 4901-entry handle list) are built on the heap.
    esp_alloc::heap_allocator!(size: 110 * 1024);

    // USB-OTG full-speed device. ESP32-S3: D+ = GPIO20, D- = GPIO19.
    let usb = Usb::new(peripherals.USB0, peripherals.GPIO20, peripherals.GPIO19);
    let mut ep_out_buffer = [0u8; 1024];
    let driver = OtgDriver::new(usb, &mut ep_out_buffer, OtgConfig::default());

    let mut usb_config = UsbConfig::new(0x303a, 0x4020);
    usb_config.manufacturer = Some("loseardes77");
    usb_config.product = Some("USB of Babel");
    usb_config.serial_number = Some("000000000001");
    usb_config.max_power = 100;
    usb_config.max_packet_size_0 = 64;
    // Class is defined at the interface (PTP 6/1/1), like a standard MTP device.
    // The embassy default (0xEF IAD composite) makes libmtp ignore the device.
    usb_config.device_class = 0;
    usb_config.device_sub_class = 0;
    usb_config.device_protocol = 0;
    usb_config.composite_with_iads = false;

    let mut config_desc = [0u8; 256];
    let mut bos_desc = [0u8; 256];
    let mut msos_desc = [0u8; 128];
    let mut control_buf = [0u8; 64];

    let mut builder = Builder::new(
        driver,
        usb_config,
        &mut config_desc,
        &mut bos_desc,
        &mut msos_desc,
        &mut control_buf,
    );

    let (mut class, mtp_string) = MtpClass::new(&mut builder);

    // Interface string "MTP" + MS OS "MTP" compat ID make hosts mount it as MTP
    // rather than treating the PTP interface as a camera.
    let mut msos = usb::MsOs { mtp_string };
    builder.handler(&mut msos);

    let mut device = builder.build();

    // The OTG bus binds its ISR during init; enable the USB interrupt line so
    // the driver's wakers fire and the spin executor makes progress.
    interrupt::enable(Interrupt::USB, Priority::max());

    let mut responder = Responder::default();
    block_on(join(device.run(), class.run(&mut responder)));
    loop {}
}
