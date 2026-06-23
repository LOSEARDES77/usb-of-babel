//! `no_std` MTP (PTP-over-USB) responder for the USB of Babel infinite filesystem.
//!
//! Pure logic: feed it the bytes of an MTP *command* container with
//! [`Responder::handle`] and it returns the *data* container (if the operation
//! has a data phase) plus the *response* container to send back. It owns a
//! [`babel_fs::Babel`] and walks it as the host browses folders. The transport
//! layer (USB-OTG bulk endpoints) only has to move bytes.
//!
//! Requires a global allocator (the firmware provides one, e.g. `esp-alloc`).
//! Ported from the reference `usb_mtp_impl.c.h`.

#![no_std]

extern crate alloc;

use alloc::vec::Vec;
use babel_fs::{Babel, HANDLE_COUNT};

const STORAGE_ID: u32 = 0x0001_0001;
const ROOT_HANDLE: u32 = 0xFFFF_FFFF;
const FIXED_DATETIME: &str = "20250808T173500.0";

const CT_COMMAND: u16 = 1;
const CT_DATA: u16 = 2;
const CT_RESPONSE: u16 = 3;

/// MTP operation codes.
pub mod op {
    pub const GET_DEVICE_INFO: u16 = 0x1001;
    pub const OPEN_SESSION: u16 = 0x1002;
    pub const CLOSE_SESSION: u16 = 0x1003;
    pub const GET_STORAGE_IDS: u16 = 0x1004;
    pub const GET_STORAGE_INFO: u16 = 0x1005;
    pub const GET_OBJECT_HANDLES: u16 = 0x1007;
    pub const GET_OBJECT_INFO: u16 = 0x1008;
    pub const GET_OBJECT: u16 = 0x1009;
    pub const GET_DEVICE_PROP_DESC: u16 = 0x1014;
    pub const GET_DEVICE_PROP_VALUE: u16 = 0x1015;
}

/// MTP response codes.
pub mod resp {
    pub const OK: u16 = 0x2001;
    pub const SESSION_NOT_OPEN: u16 = 0x2003;
    pub const OPERATION_NOT_SUPPORTED: u16 = 0x2005;
    pub const PARAMETER_NOT_SUPPORTED: u16 = 0x2006;
    pub const INVALID_STORAGE_ID: u16 = 0x2008;
    pub const SESSION_ALREADY_OPEN: u16 = 0x201E;
}

// object formats
const FMT_UNDEFINED: u16 = 0x3000;
const FMT_ASSOCIATION: u16 = 0x3001;
const FMT_TEXT: u16 = 0x3004;
// association type
const ASSOC_FOLDER: u16 = 0x0001;
// device property
const DPC_FRIENDLY_NAME: u16 = 0xD402;
const DTC_STR: u16 = 0xFFFF;

const MANUFACTURER: &str = "loseardes77";
const MODEL: &str = "USB of Babel";
const VERSION: &str = "1.0";
const FRIENDLY_NAME: &str = "USB of Babel";

const OPS_SUPPORTED: &[u16] = &[
    op::GET_DEVICE_INFO,
    op::OPEN_SESSION,
    op::CLOSE_SESSION,
    op::GET_STORAGE_IDS,
    op::GET_STORAGE_INFO,
    op::GET_OBJECT_HANDLES,
    op::GET_OBJECT_INFO,
    op::GET_OBJECT,
    op::GET_DEVICE_PROP_DESC,
    op::GET_DEVICE_PROP_VALUE,
];
const PLAYBACK_FORMATS: &[u16] = &[FMT_ASSOCIATION, FMT_TEXT, FMT_UNDEFINED];

/// What to send back to the host for one command.
pub struct Reply {
    /// Data-phase container, if this operation produces one.
    pub data: Option<Vec<u8>>,
    /// Response-phase container (always present).
    pub response: Vec<u8>,
}

/// A parsed MTP command container.
struct Command {
    code: u16,
    txn: u32,
    params: [u32; 5],
}

impl Command {
    fn parse(buf: &[u8]) -> Option<Command> {
        if buf.len() < 12 {
            return None;
        }
        let ctype = u16::from_le_bytes([buf[4], buf[5]]);
        if ctype != CT_COMMAND {
            return None;
        }
        let code = u16::from_le_bytes([buf[6], buf[7]]);
        let txn = u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]);
        let mut params = [0u32; 5];
        let mut i = 0;
        let mut off = 12;
        while i < 5 && off + 4 <= buf.len() {
            params[i] = u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]);
            i += 1;
            off += 4;
        }
        Some(Command { code, txn, params })
    }
}

/// Little-endian MTP dataset writer.
struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    fn new() -> Self {
        Self { buf: Vec::new() }
    }
    fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    fn raw(&mut self, v: &[u8]) {
        self.buf.extend_from_slice(v);
    }
    /// MTP string: 1-byte char count (incl. null), then UTF-16LE incl. null.
    /// Empty string is a single 0 byte. Input is treated as ASCII.
    fn mtp_str(&mut self, s: &[u8]) {
        if s.is_empty() {
            self.buf.push(0);
            return;
        }
        self.buf.push((s.len() + 1) as u8);
        for &c in s {
            self.u16(c as u16);
        }
        self.u16(0);
    }
    fn auint16(&mut self, v: &[u16]) {
        self.u32(v.len() as u32);
        for &x in v {
            self.u16(x);
        }
    }
    fn auint32(&mut self, v: &[u32]) {
        self.u32(v.len() as u32);
        for &x in v {
            self.u32(x);
        }
    }
}

fn container(ctype: u16, code: u16, txn: u32, payload: &[u8]) -> Vec<u8> {
    let len = (12 + payload.len()) as u32;
    let mut v = Vec::with_capacity(len as usize);
    v.extend_from_slice(&len.to_le_bytes());
    v.extend_from_slice(&ctype.to_le_bytes());
    v.extend_from_slice(&code.to_le_bytes());
    v.extend_from_slice(&txn.to_le_bytes());
    v.extend_from_slice(payload);
    v
}

/// MTP responder over a [`Babel`] walk.
pub struct Responder {
    fs: Babel,
    session: bool,
    prev_parent: u32,
    depth: u32,
    serial: Vec<u8>,
}

impl Default for Responder {
    fn default() -> Self {
        Self::new(b"000000000000")
    }
}

impl Responder {
    /// New responder. `serial` is the device serial reported in DeviceInfo
    /// (the reference firmware uses the MAC address without delimiters).
    pub fn new(serial: &[u8]) -> Self {
        Self {
            fs: Babel::new(),
            session: false,
            prev_parent: 0,
            depth: 0,
            serial: serial.to_vec(),
        }
    }

    /// Handle one MTP command container, returning the bytes to send back.
    pub fn handle(&mut self, command: &[u8]) -> Reply {
        let cmd = match Command::parse(command) {
            Some(c) => c,
            None => return self.reply_only(0, resp::OPERATION_NOT_SUPPORTED),
        };

        // Session gate: only DeviceInfo and OpenSession are allowed before a
        // session exists.
        if !self.session && cmd.code != op::GET_DEVICE_INFO && cmd.code != op::OPEN_SESSION {
            return self.reply_only(cmd.txn, resp::SESSION_NOT_OPEN);
        }

        match cmd.code {
            op::GET_DEVICE_INFO => self.device_info(&cmd),
            op::OPEN_SESSION => self.open_session(&cmd),
            op::CLOSE_SESSION => self.close_session(&cmd),
            op::GET_STORAGE_IDS => self.storage_ids(&cmd),
            op::GET_STORAGE_INFO => self.storage_info(&cmd),
            op::GET_OBJECT_HANDLES => self.object_handles(&cmd),
            op::GET_OBJECT_INFO => self.object_info(&cmd),
            op::GET_OBJECT => self.object(&cmd),
            op::GET_DEVICE_PROP_DESC => self.prop_desc(&cmd),
            op::GET_DEVICE_PROP_VALUE => self.prop_value(&cmd),
            _ => self.reply_only(cmd.txn, resp::OPERATION_NOT_SUPPORTED),
        }
    }

    // --- helpers ---

    fn reply_only(&self, txn: u32, code: u16) -> Reply {
        Reply {
            data: None,
            response: container(CT_RESPONSE, code, txn, &[]),
        }
    }

    fn reply_data(&self, txn: u32, op_code: u16, dataset: &[u8]) -> Reply {
        Reply {
            data: Some(container(CT_DATA, op_code, txn, dataset)),
            response: container(CT_RESPONSE, resp::OK, txn, &[]),
        }
    }

    // --- handlers ---

    fn device_info(&self, cmd: &Command) -> Reply {
        let mut w = Writer::new();
        w.u16(100); // standard version 1.00
        w.u32(6); // vendor extension id: MTP
        w.u16(100); // vendor extension version
        w.mtp_str(b"microsoft.com: 1.0;");
        w.u16(0); // functional mode: standard
        w.auint16(OPS_SUPPORTED);
        w.auint16(&[]); // events supported
        w.auint16(&[DPC_FRIENDLY_NAME]); // device properties supported
        w.auint16(&[]); // capture formats
        w.auint16(PLAYBACK_FORMATS);
        w.mtp_str(MANUFACTURER.as_bytes());
        w.mtp_str(MODEL.as_bytes());
        w.mtp_str(VERSION.as_bytes());
        w.mtp_str(&self.serial);
        self.reply_data(cmd.txn, cmd.code, &w.buf)
    }

    fn open_session(&mut self, cmd: &Command) -> Reply {
        // Idempotent on purpose: a previous host (e.g. the desktop's MTP
        // auto-probe) may have left a session open without closing it. Strictly
        // returning SESSION_ALREADY_OPEN would then make every later mount fail,
        // so we just reset to a clean root state and accept.
        self.session = true;
        self.fs.reset();
        self.prev_parent = 0;
        self.depth = 0;
        self.reply_only(cmd.txn, resp::OK)
    }

    fn close_session(&mut self, cmd: &Command) -> Reply {
        if !self.session {
            return self.reply_only(cmd.txn, resp::SESSION_NOT_OPEN);
        }
        self.session = false;
        self.reply_only(cmd.txn, resp::OK)
    }

    fn storage_ids(&self, cmd: &Command) -> Reply {
        let mut w = Writer::new();
        w.auint32(&[STORAGE_ID]);
        self.reply_data(cmd.txn, cmd.code, &w.buf)
    }

    fn storage_info(&self, cmd: &Command) -> Reply {
        if cmd.params[0] != STORAGE_ID {
            return self.reply_only(cmd.txn, resp::INVALID_STORAGE_ID);
        }
        let mut w = Writer::new();
        w.u16(0x0003); // storage type: fixed ROM
        w.u16(0x0003); // filesystem: generic hierarchical
        w.u16(0x0001); // access: read-only without object deletion
        w.u64(0x7FFF_FFFF); // max capacity
        w.u64(0); // free space (bytes)
        w.u32(0); // free space (objects)
        w.mtp_str(b"disk"); // storage description
        w.mtp_str(b"vol"); // volume identifier
        self.reply_data(cmd.txn, cmd.code, &w.buf)
    }

    fn object_handles(&mut self, cmd: &Command) -> Reply {
        let storage = cmd.params[0];
        if storage != ROOT_HANDLE && storage != STORAGE_ID {
            return self.reply_only(cmd.txn, resp::INVALID_STORAGE_ID);
        }
        let parent = cmd.params[2];
        if parent == ROOT_HANDLE {
            self.fs.reset();
            self.prev_parent = 0;
            self.depth = 0;
        } else if parent != self.prev_parent {
            self.fs.enter(parent);
            self.prev_parent = parent;
            self.depth += 1;
        }

        let base = self.depth * HANDLE_COUNT;
        let mut handles = Vec::with_capacity(HANDLE_COUNT as usize);
        for i in 0..HANDLE_COUNT {
            handles.push(i + 1 + base);
        }
        let mut w = Writer::new();
        w.auint32(&handles);
        self.reply_data(cmd.txn, cmd.code, &w.buf)
    }

    fn object_info(&self, cmd: &Command) -> Reply {
        let handle = cmd.params[0];
        let is_file = Babel::is_file(handle);

        let mut w = Writer::new();
        w.u32(STORAGE_ID);
        w.u16(if is_file { FMT_TEXT } else { FMT_ASSOCIATION });
        w.u16(0x0001); // protection: read-only
        w.u32(if is_file {
            self.fs.file_contents().len() as u32
        } else {
            0xFFFF_FFFF
        }); // object compressed size
        w.u16(FMT_UNDEFINED); // thumb format
        w.u32(0); // thumb compressed size
        w.u32(0); // thumb pix width
        w.u32(0); // thumb pix height
        w.u32(0); // image pix width
        w.u32(0); // image pix height
        w.u32(0); // image bit depth
        w.u32(0); // parent object
        w.u16(if is_file { 0 } else { ASSOC_FOLDER }); // association type
        w.u32(0); // association description
        w.u32(0); // sequence number
        if is_file {
            w.mtp_str(b"file");
        } else {
            w.mtp_str(&Babel::dir_name(handle));
        }
        w.mtp_str(FIXED_DATETIME.as_bytes()); // date created
        w.mtp_str(FIXED_DATETIME.as_bytes()); // date modified
        w.mtp_str(b""); // keywords
        self.reply_data(cmd.txn, cmd.code, &w.buf)
    }

    fn object(&self, cmd: &Command) -> Reply {
        // Streams the file in the current folder (set by prior GetObjectHandles).
        let mut w = Writer::new();
        w.raw(self.fs.file_contents());
        self.reply_data(cmd.txn, cmd.code, &w.buf)
    }

    fn prop_desc(&self, cmd: &Command) -> Reply {
        if cmd.params[0] as u16 != DPC_FRIENDLY_NAME {
            return self.reply_only(cmd.txn, resp::PARAMETER_NOT_SUPPORTED);
        }
        let mut w = Writer::new();
        w.u16(DPC_FRIENDLY_NAME);
        w.u16(DTC_STR);
        w.u8(0); // get only
        w.mtp_str(FRIENDLY_NAME.as_bytes()); // factory default
        w.mtp_str(FRIENDLY_NAME.as_bytes()); // current value
        w.u8(0); // no form
        self.reply_data(cmd.txn, cmd.code, &w.buf)
    }

    fn prop_value(&self, cmd: &Command) -> Reply {
        if cmd.params[0] as u16 != DPC_FRIENDLY_NAME {
            return self.reply_only(cmd.txn, resp::PARAMETER_NOT_SUPPORTED);
        }
        let mut w = Writer::new();
        w.mtp_str(FRIENDLY_NAME.as_bytes());
        self.reply_data(cmd.txn, cmd.code, &w.buf)
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    fn cmd(code: u16, params: &[u32]) -> Vec<u8> {
        let mut payload = Vec::new();
        for &p in params {
            payload.extend_from_slice(&p.to_le_bytes());
        }
        container(CT_COMMAND, code, 7, &payload)
    }

    fn resp_code(c: &[u8]) -> u16 {
        u16::from_le_bytes([c[6], c[7]])
    }
    /// dataset payload of a data container (strip 12-byte header)
    fn payload(c: &[u8]) -> &[u8] {
        &c[12..]
    }

    fn opened() -> Responder {
        let mut r = Responder::default();
        let reply = r.handle(&cmd(op::OPEN_SESSION, &[1]));
        assert!(reply.data.is_none());
        assert_eq!(resp_code(&reply.response), resp::OK);
        r
    }

    #[test]
    fn rejects_ops_before_session() {
        let mut r = Responder::default();
        let reply = r.handle(&cmd(op::GET_STORAGE_IDS, &[]));
        assert_eq!(resp_code(&reply.response), resp::SESSION_NOT_OPEN);
    }

    #[test]
    fn device_info_allowed_before_session() {
        let mut r = Responder::default();
        let reply = r.handle(&cmd(op::GET_DEVICE_INFO, &[]));
        assert_eq!(resp_code(&reply.response), resp::OK);
        assert!(reply.data.is_some());
    }

    #[test]
    fn reopen_is_idempotent() {
        // A second OpenSession must succeed (and reset state) so a mount can
        // recover from a host that left a session open.
        let mut r = opened();
        let reply = r.handle(&cmd(op::OPEN_SESSION, &[1]));
        assert!(reply.data.is_none());
        assert_eq!(resp_code(&reply.response), resp::OK);
    }

    #[test]
    fn storage_ids_returns_our_storage() {
        let mut r = opened();
        let reply = r.handle(&cmd(op::GET_STORAGE_IDS, &[]));
        let p = payload(reply.data.as_ref().unwrap());
        assert_eq!(u32::from_le_bytes([p[0], p[1], p[2], p[3]]), 1); // count
        assert_eq!(u32::from_le_bytes([p[4], p[5], p[6], p[7]]), STORAGE_ID);
    }

    #[test]
    fn root_listing_has_all_handles() {
        let mut r = opened();
        let reply = r.handle(&cmd(op::GET_OBJECT_HANDLES, &[ROOT_HANDLE, 0, ROOT_HANDLE]));
        let p = payload(reply.data.as_ref().unwrap());
        let count = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
        assert_eq!(count, HANDLE_COUNT);
        // first handle at root is 1
        assert_eq!(u32::from_le_bytes([p[4], p[5], p[6], p[7]]), 1);
    }

    #[test]
    fn object_info_names_dirs_and_file() {
        let mut r = opened();
        r.handle(&cmd(op::GET_OBJECT_HANDLES, &[ROOT_HANDLE, 0, ROOT_HANDLE]));
        // dir handle 1 -> "AA"
        let reply = r.handle(&cmd(op::GET_OBJECT_INFO, &[1]));
        let p = payload(reply.data.as_ref().unwrap());
        // filename string starts after the 52-byte fixed ObjectInfo header
        let name_count = p[52];
        assert_eq!(name_count, 3); // 'A','A',null
        assert_eq!(p[53], b'A');
        assert_eq!(p[55], b'A');
        // the file handle -> "file"
        let reply = r.handle(&cmd(op::GET_OBJECT_INFO, &[HANDLE_COUNT]));
        let p = payload(reply.data.as_ref().unwrap());
        assert_eq!(p[52], 5); // 'f','i','l','e',null
        assert_eq!(p[53], b'f');
    }

    #[test]
    fn get_object_streams_path_bytes() {
        // Navigate root -> folder 1 -> folder 1, then read the file. Must equal
        // what babel_fs computes for that handle path.
        let mut expected = Babel::new();
        expected.enter(1);
        expected.enter(1);
        let want = expected.file_contents().to_vec();

        let mut r = opened();
        r.handle(&cmd(op::GET_OBJECT_HANDLES, &[ROOT_HANDLE, 0, ROOT_HANDLE]));
        // enter folder displayed as handle 1 at root
        r.handle(&cmd(op::GET_OBJECT_HANDLES, &[ROOT_HANDLE, 0, 1]));
        // enter folder displayed as handle (1 + 1*HANDLE_COUNT) at depth 1
        r.handle(&cmd(
            op::GET_OBJECT_HANDLES,
            &[ROOT_HANDLE, 0, 1 + HANDLE_COUNT],
        ));
        let reply = r.handle(&cmd(op::GET_OBJECT, &[2 + 2 * HANDLE_COUNT]));
        assert_eq!(payload(reply.data.as_ref().unwrap()), want.as_slice());
    }

    #[test]
    fn unsupported_op_reported() {
        let mut r = opened();
        let reply = r.handle(&cmd(0x100D /* SendObject */, &[]));
        assert_eq!(resp_code(&reply.response), resp::OPERATION_NOT_SUPPORTED);
    }
}
