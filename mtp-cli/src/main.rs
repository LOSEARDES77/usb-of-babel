//! Minimal MTP client over raw USB for the USB of Babel.
//!
//! Talks the PTP/MTP container protocol directly to the device, bypassing
//! gvfs/KDE (which fight over the interface). Browse the infinite tree and
//! download the `file` at any path.
//!
//! Usage:
//!   mtp-cli                       interactive browser
//!   mtp-cli /AB/cd [out]          download the file at /AB/cd to `out`
//!
//! Each folder holds 4900 subfolders (2-char names from the alphabet) and one
//! file named `file`, whose bytes are determined by the path.

use std::io::{self, Write};
use std::time::Duration;

use babel_fs::{Babel, ALPHABET, HANDLE_COUNT, NAME_LEN};
use rusb::{Direction, GlobalContext, TransferType};

const VID: u16 = 0x303a;
const PID: u16 = 0x4020;
const ROOT: u32 = 0xFFFF_FFFF;
const TIMEOUT: Duration = Duration::from_secs(3);

// MTP op codes
const OPEN_SESSION: u16 = 0x1002;
const GET_OBJECT_HANDLES: u16 = 0x1007;
const GET_OBJECT_INFO: u16 = 0x1008;
const GET_OBJECT: u16 = 0x1009;
const RESP_OK: u16 = 0x2001;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

struct Mtp {
    handle: rusb::DeviceHandle<GlobalContext>,
    ep_in: u8,
    ep_out: u8,
    iface: u8,
    txn: u32,
}

impl Mtp {
    fn open() -> Result<Mtp> {
        let dev = rusb::devices()?
            .iter()
            .find(|d| {
                d.device_descriptor()
                    .map(|dd| dd.vendor_id() == VID && dd.product_id() == PID)
                    .unwrap_or(false)
            })
            .ok_or("USB of Babel (303a:4020) not found — is it plugged in?")?;

        let cfg = dev.active_config_descriptor()?;
        let intf = cfg.interfaces().next().ok_or("no interface")?;
        let desc = intf.descriptors().next().ok_or("no alt setting")?;
        let (mut ep_in, mut ep_out) = (0, 0);
        for ep in desc.endpoint_descriptors() {
            if ep.transfer_type() == TransferType::Bulk {
                match ep.direction() {
                    Direction::In => ep_in = ep.address(),
                    Direction::Out => ep_out = ep.address(),
                }
            }
        }
        let iface = desc.interface_number();

        let handle = dev.open().map_err(|e| {
            format!("open failed ({e}). If busy, the desktop MTP backend has it; \
                     unmount it (or `pkill -9 gvfsd-mtp; pkill -9 kiod6`) and retry.")
        })?;
        // Resync the device: a desktop client killed mid-transfer can leave the
        // bulk pipes mid-stream. A USB reset returns it to a clean state.
        let _ = handle.reset();
        let _ = handle.set_auto_detach_kernel_driver(true);
        handle.claim_interface(iface).map_err(|e| {
            format!("claim failed ({e}). Busy — unmount in your file manager, or run \
                     `pkill -9 gvfsd-mtp; pkill -9 kiod6`, then retry.")
        })?;

        let mtp = Mtp { handle, ep_in, ep_out, iface, txn: 1 };
        mtp.flush();
        Ok(mtp)
    }

    /// Discard any stale bytes left in the IN pipe by a previously interrupted
    /// client (e.g. a desktop MTP backend killed mid-transfer), so our first
    /// transaction starts aligned.
    fn flush(&self) {
        let _ = self.handle.clear_halt(self.ep_in);
        let _ = self.handle.clear_halt(self.ep_out);
        let mut buf = [0u8; 512];
        let short = Duration::from_millis(60);
        for _ in 0..64 {
            match self.handle.read_bulk(self.ep_in, &mut buf, short) {
                Ok(n) if n > 0 => continue,
                _ => break,
            }
        }
    }

    fn send_command(&mut self, code: u16, params: &[u32]) -> Result<()> {
        let len = 12 + params.len() * 4;
        let mut v = Vec::with_capacity(len);
        v.extend_from_slice(&(len as u32).to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes()); // container type: command
        v.extend_from_slice(&code.to_le_bytes());
        v.extend_from_slice(&self.txn.to_le_bytes());
        for p in params {
            v.extend_from_slice(&p.to_le_bytes());
        }
        self.handle.write_bulk(self.ep_out, &v, TIMEOUT)?;
        Ok(())
    }

    /// Read one full MTP container (following the length field across packets).
    fn read_container(&self) -> Result<Vec<u8>> {
        let mut buf = [0u8; 512];
        let n = self.handle.read_bulk(self.ep_in, &mut buf, TIMEOUT)?;
        let mut data = buf[..n].to_vec();
        if data.len() >= 4 {
            let total = u32::from_le_bytes([data[0], data[1], data[2], data[3]]) as usize;
            while data.len() < total {
                let n = self.handle.read_bulk(self.ep_in, &mut buf, TIMEOUT)?;
                data.extend_from_slice(&buf[..n]);
                if n < buf.len() {
                    break;
                }
            }
        }
        Ok(data)
    }

    fn check_response(&self) -> Result<()> {
        let resp = self.read_container()?;
        if resp.len() < 8 {
            return Err("short response".into());
        }
        let code = u16::from_le_bytes([resp[6], resp[7]]);
        if code != RESP_OK {
            return Err(format!("device returned response {code:#06x}").into());
        }
        Ok(())
    }

    /// Open a session, tolerating SESSION_ALREADY_OPEN (a previous client may
    /// have left one open). We reset to root right after, so existing state is
    /// harmless.
    fn open_session(&mut self) -> Result<()> {
        self.send_command(OPEN_SESSION, &[1])?;
        let resp = self.read_container()?;
        let code = u16::from_le_bytes([resp[6], resp[7]]);
        self.txn = self.txn.wrapping_add(1);
        match code {
            RESP_OK | 0x201E /* SESSION_ALREADY_OPEN */ => Ok(()),
            other => Err(format!("OpenSession failed: {other:#06x}").into()),
        }
    }

    /// Operation with no data phase.
    #[allow(dead_code)]
    fn simple_op(&mut self, code: u16, params: &[u32]) -> Result<()> {
        self.send_command(code, params)?;
        self.check_response()?;
        self.txn = self.txn.wrapping_add(1);
        Ok(())
    }

    /// Operation with a data phase; returns the dataset (container minus header).
    fn data_op(&mut self, code: u16, params: &[u32]) -> Result<Vec<u8>> {
        self.send_command(code, params)?;
        let data = self.read_container()?;
        self.check_response()?;
        self.txn = self.txn.wrapping_add(1);
        Ok(data.get(12..).unwrap_or(&[]).to_vec())
    }

    /// Walk the device to a path, leaving it positioned in that folder.
    /// Returns the depth (number of folders descended).
    fn navigate(&mut self, names: &[[u8; NAME_LEN]]) -> Result<u32> {
        self.open_session()?;
        self.data_op(GET_OBJECT_HANDLES, &[ROOT, 0, ROOT])?; // reset to root
        for (d, name) in names.iter().enumerate() {
            let handle = name_value(name) + 1 + d as u32 * HANDLE_COUNT;
            self.data_op(GET_OBJECT_HANDLES, &[ROOT, 0, handle])?;
        }
        Ok(names.len() as u32)
    }

    /// Bytes of the `file` in the folder at `depth`.
    fn download(&mut self, depth: u32) -> Result<Vec<u8>> {
        let file_handle = HANDLE_COUNT + depth * HANDLE_COUNT;
        self.data_op(GET_OBJECT, &[file_handle])
    }

    /// Size of the file in the current folder, from its ObjectInfo.
    fn file_size(&mut self, depth: u32) -> Result<u32> {
        let file_handle = HANDLE_COUNT + depth * HANDLE_COUNT;
        let info = self.data_op(GET_OBJECT_INFO, &[file_handle])?;
        // object_compressed_size is a u32 at offset 8 of the ObjectInfo dataset.
        Ok(u32::from_le_bytes([info[8], info[9], info[10], info[11]]))
    }
}

impl Drop for Mtp {
    fn drop(&mut self) {
        let _ = self.handle.release_interface(self.iface);
    }
}

/// Decode a 2-char directory name into its 0-based value.
fn name_value(name: &[u8; NAME_LEN]) -> u32 {
    let mut v = 0u32;
    for &c in name {
        let pos = ALPHABET.iter().position(|&a| a == c).unwrap_or(0) as u32;
        v = v * babel_fs::ALPHABET_LEN + pos;
    }
    v
}

/// Parse "/AB/cd" into directory-name segments, validating the alphabet.
fn parse_path(s: &str) -> Result<Vec<[u8; NAME_LEN]>> {
    let mut out = Vec::new();
    for seg in s.split('/').filter(|s| !s.is_empty()) {
        let b = seg.as_bytes();
        if b.len() != NAME_LEN {
            return Err(format!("segment '{seg}' must be {NAME_LEN} chars").into());
        }
        if let Some(c) = b.iter().find(|c| !ALPHABET.contains(c)) {
            return Err(format!("char '{}' not in the Babel alphabet", *c as char).into());
        }
        out.push([b[0], b[1]]);
    }
    Ok(out)
}

fn path_string(names: &[[u8; NAME_LEN]]) -> String {
    if names.is_empty() {
        return "/".into();
    }
    let mut s = String::new();
    for n in names {
        s.push('/');
        s.push(n[0] as char);
        s.push(n[1] as char);
    }
    s
}

fn save(bytes: &[u8], out: &str) -> Result<()> {
    std::fs::write(out, bytes)?;
    println!("saved {} bytes to {out}", bytes.len());
    Ok(())
}

fn run_interactive(mtp: &mut Mtp) -> Result<()> {
    let mut path: Vec<[u8; NAME_LEN]> = Vec::new();
    let first = ALPHABET[0] as char;
    let last = ALPHABET[(babel_fs::ALPHABET_LEN - 1) as usize] as char;
    println!("USB of Babel browser. Commands: ls, cd <name>, cd .., pwd, get [out], info, help, quit");
    loop {
        print!("babel:{}> ", path_string(&path));
        io::stdout().flush()?;
        let mut line = String::new();
        if io::stdin().read_line(&mut line)? == 0 {
            break; // EOF
        }
        let mut it = line.split_whitespace();
        let cmd = it.next().unwrap_or("");
        let arg = it.next();
        match cmd {
            "" => {}
            "quit" | "exit" | "q" => break,
            "help" | "h" => println!(
                "ls | cd <2-char name> | cd .. | pwd | get [outfile] | info | quit"
            ),
            "pwd" => println!("{}", path_string(&path)),
            "ls" => println!(
                "{} subfolders ({first}{first}..{last}{last}, {NAME_LEN}-char names) + 1 file 'file' (download with `get`)",
                HANDLE_COUNT - 1
            ),
            "info" => match mtp.navigate(&path).and_then(|d| mtp.file_size(d)) {
                Ok(sz) => println!("file in {} is {sz} bytes", path_string(&path)),
                Err(e) => eprintln!("error: {e}"),
            },
            "cd" => match arg {
                Some("..") => {
                    path.pop();
                }
                Some(name) => match parse_path(name) {
                    Ok(segs) if segs.len() == 1 => path.push(segs[0]),
                    Ok(_) => eprintln!("give a single 2-char name"),
                    Err(e) => eprintln!("{e}"),
                },
                None => eprintln!("usage: cd <name> | cd .."),
            },
            "get" => {
                let out = arg.unwrap_or("babel_file").to_string();
                match mtp.navigate(&path).and_then(|d| mtp.download(d)) {
                    Ok(bytes) => {
                        if let Err(e) = save(&bytes, &out) {
                            eprintln!("error: {e}");
                        }
                    }
                    Err(e) => eprintln!("error: {e}"),
                }
            }
            other => eprintln!("unknown command '{other}' (try `help`)"),
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut mtp = Mtp::open()?;

    if args.is_empty() {
        run_interactive(&mut mtp)?;
    } else {
        let names = parse_path(&args[0])?;
        let out = args.get(1).cloned().unwrap_or_else(|| "babel_file".into());
        let depth = mtp.navigate(&names)?;
        let bytes = mtp.download(depth)?;
        save(&bytes, &out)?;

        // Self-check: the downloaded bytes must equal what babel-fs computes.
        let mut fs = Babel::new();
        for name in &names {
            fs.enter(name_value(name) + 1);
        }
        if fs.file_contents() == bytes.as_slice() {
            println!("verified against babel-fs ✓");
        } else {
            eprintln!("warning: bytes differ from babel-fs prediction");
        }
    }
    Ok(())
}
