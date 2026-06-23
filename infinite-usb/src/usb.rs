//! USB transport for the MTP responder.
//!
//! Registers a Still Image (PTP/MTP) interface on the device and bridges its
//! bulk endpoints to [`babel_mtp::Responder`]: read a command container from
//! bulk-OUT, hand it to the responder, stream the data and response containers
//! back over bulk-IN.

use babel_mtp::Responder;
use embassy_usb::control::{InResponse, Recipient, Request, RequestType};
use embassy_usb::driver::{Driver, Endpoint, EndpointError, EndpointIn, EndpointOut};
use embassy_usb::types::StringIndex;
use embassy_usb::{Builder, Handler};

/// Vendor request code advertised in the MS OS 1.0 string descriptor.
const MS_VENDOR_CODE: u8 = 0x01;

/// Microsoft OS 1.0 descriptor handler. Without it Linux (libmtp/gvfs) treats a
/// PTP-class device as a camera, not an MTP volume. We advertise the "MTP"
/// compatible ID so hosts mount it as MTP — matching the reference firmware.
pub struct MsOs {
    /// Index of the interface string; libmtp keys MTP detection on it being "MTP".
    pub mtp_string: StringIndex,
}

impl Handler for MsOs {
    fn get_string(&mut self, index: StringIndex, _lang_id: u16) -> Option<&str> {
        // String index 0xEE is the magic Microsoft OS string. embassy frames the
        // returned &str as a UTF-16 string descriptor, so encode the structure
        // directly: "MSFT100" + a char whose UTF-16LE is [vendor_code, 0x00].
        // That yields the exact 18-byte descriptor the spec requires.
        if index.0 == 0xEE {
            Some("MSFT100\u{0001}")
        } else if index == self.mtp_string {
            // libmtp treats a PTP-class interface as MTP only when its interface
            // string is "MTP"; otherwise it's left to the camera (gphoto2) stack.
            Some("MTP")
        } else {
            None
        }
    }

    fn control_in<'a>(&'a mut self, req: Request, buf: &'a mut [u8]) -> Option<InResponse<'a>> {
        // Extended Compat ID: vendor device-IN request, bRequest = vendor code,
        // wIndex = 0x0004.
        if req.request_type == RequestType::Vendor
            && req.recipient == Recipient::Device
            && req.request == MS_VENDOR_CODE
            && req.index == 0x0004
        {
            let desc = compat_id_mtp();
            let n = core::cmp::min(desc.len(), buf.len());
            buf[..n].copy_from_slice(&desc[..n]);
            return Some(InResponse::Accepted(&buf[..n]));
        }
        None
    }
}

/// Microsoft OS 1.0 Extended Compat ID feature descriptor advertising "MTP".
fn compat_id_mtp() -> [u8; 40] {
    let mut d = [0u8; 40];
    // Header (16 bytes)
    d[0..4].copy_from_slice(&40u32.to_le_bytes()); // dwLength
    d[4..6].copy_from_slice(&0x0100u16.to_le_bytes()); // bcdVersion 1.0
    d[6..8].copy_from_slice(&0x0004u16.to_le_bytes()); // wIndex: compat ID
    d[8] = 1; // bCount: one function section
    // d[9..16] reserved (zero)
    // Function section (24 bytes) at offset 16
    d[16] = 0; // bFirstInterfaceNumber
    d[17] = 1; // reserved, must be 1
    d[18..21].copy_from_slice(b"MTP"); // compatibleID[8], zero-padded
    // d[21..26] compatibleID padding, d[26..34] subCompatibleID, d[34..40] reserved
    d
}

/// Full-speed bulk endpoints are limited to 64-byte packets.
pub const MAX_PACKET: u16 = 64;

/// MTP class: Still Image (0x06) / PTP (subclass 0x01, protocol 0x01).
pub struct MtpClass<'d, D: Driver<'d>> {
    read_ep: D::EndpointOut,
    write_ep: D::EndpointIn,
    // Required by the MTP/PTP descriptor; the device never sends events.
    _intr_ep: D::EndpointIn,
}

impl<'d, D: Driver<'d>> MtpClass<'d, D> {
    /// Add the MTP interface and its endpoints to the USB device.
    pub fn new(builder: &mut Builder<'d, D>) -> (Self, StringIndex) {
        let mut func = builder.function(0x06, 0x01, 0x01);
        let mut iface = func.interface();
        let mtp_string = iface.string();
        let mut alt = iface.alt_setting(0x06, 0x01, 0x01, Some(mtp_string));
        let write_ep = alt.endpoint_bulk_in(None, MAX_PACKET);
        let read_ep = alt.endpoint_bulk_out(None, MAX_PACKET);
        let intr_ep = alt.endpoint_interrupt_in(None, 8, 16);
        drop(func);
        (
            Self {
                read_ep,
                write_ep,
                _intr_ep: intr_ep,
            },
            mtp_string,
        )
    }

    /// Send a full MTP container over bulk-IN, packetized to [`MAX_PACKET`],
    /// with a terminating zero-length packet when the size is an exact multiple
    /// of the packet size (so the host knows the transfer ended).
    async fn send(&mut self, data: &[u8]) -> Result<(), EndpointError> {
        let mps = MAX_PACKET as usize;
        let mut off = 0;
        while off < data.len() {
            let end = core::cmp::min(off + mps, data.len());
            self.write_ep.write(&data[off..end]).await?;
            off = end;
        }
        if data.is_empty() || data.len() % mps == 0 {
            self.write_ep.write(&[]).await?;
        }
        Ok(())
    }

    /// Service MTP commands forever. Each command container fits in one
    /// full-speed packet (12-byte header + up to five 32-bit parameters).
    pub async fn run(&mut self, responder: &mut Responder) -> ! {
        let mut cmd = [0u8; MAX_PACKET as usize];
        loop {
            self.read_ep.wait_enabled().await;
            loop {
                let n = match self.read_ep.read(&mut cmd).await {
                    Ok(n) => n,
                    Err(_) => break, // endpoint disabled (bus reset) -> re-arm
                };
                let reply = responder.handle(&cmd[..n]);
                if let Some(data) = reply.data {
                    if self.send(&data).await.is_err() {
                        break;
                    }
                }
                if self.send(&reply.response).await.is_err() {
                    break;
                }
            }
        }
    }
}
