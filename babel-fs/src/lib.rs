//! `no_std` core of the Library-of-Babel infinite filesystem ("USB of Babel").
//!
//! Every folder contains the *same* set of children: [`DIR_OBJECTS`] subfolders
//! (named with [`NAME_LEN`] characters from [`ALPHABET`]) plus exactly one file
//! named `file`. Descending into subfolders accumulates a big-number in a
//! byte buffer; the contents of `file` in the current folder are exactly the
//! bytes that big-number decodes to. So every possible byte sequence lives at
//! some path — an infinite, fully deterministic, storage-free filesystem.
//!
//! This is a faithful port of the buffer arithmetic from the reference C
//! firmware (`usb_mtp_impl.c.h`). It uses no heap and a fixed-size buffer, so it
//! runs unchanged on the ESP32-S3. The arithmetic is verified equivalent to the
//! host-side resolver (bijective base-256 → bijective base-`DIR_OBJECTS`) by the
//! tests in this crate.

#![no_std]

/// Alphabet used for directory names. Order is significant — it defines the
/// mapping between handles and names and must match the resolver.
pub const ALPHABET: &[u8; 70] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789! &()-_+";

/// Number of usable alphabet characters.
pub const ALPHABET_LEN: u32 = 70;

/// Characters per directory name.
pub const NAME_LEN: usize = 2;

/// Subfolders per folder: `ALPHABET_LEN ^ NAME_LEN` = 4900.
pub const DIR_OBJECTS: u32 = ALPHABET_LEN.pow(NAME_LEN as u32);

/// Total children per folder: every subfolder plus the single `file`.
/// Also the modulus used to normalize handles across directory depth.
pub const HANDLE_COUNT: u32 = DIR_OBJECTS + 1;

/// Normalized handle of the single file present in every folder.
pub const FILE_HANDLE: u32 = HANDLE_COUNT;

/// Buffer capacity. The reference firmware uses 4096; a little headroom is kept
/// because the ported arithmetic may touch one slot past the current length.
const CAP: usize = 4096 + 16;

/// State of the Babel filesystem walk: a little-endian base-256 big-number in
/// `buf[..len]` representing the path from the root to the current folder.
pub struct Babel {
    buf: [u8; CAP],
    len: usize,
}

impl Default for Babel {
    fn default() -> Self {
        Self::new()
    }
}

impl Babel {
    /// New walker positioned at the root. `file` here is empty.
    pub const fn new() -> Self {
        Self {
            buf: [0; CAP],
            len: 0,
        }
    }

    /// Reset back to the root directory.
    pub fn reset(&mut self) {
        self.len = 0;
        self.buf[0] = 0;
    }

    /// Normalize a host-visible handle (which carries a depth offset) into the
    /// canonical `1..=HANDLE_COUNT` range.
    #[inline]
    pub fn normalize(handle: u32) -> u32 {
        (handle - 1) % HANDLE_COUNT + 1
    }

    /// Is this handle the `file` object (rather than a subfolder)?
    #[inline]
    pub fn is_file(handle: u32) -> bool {
        Self::normalize(handle) == FILE_HANDLE
    }

    /// Name of the subfolder with the given handle (normalized internally).
    pub fn dir_name(handle: u32) -> [u8; NAME_LEN] {
        let mut index = Self::normalize(handle) - 1;
        let mut name = [0u8; NAME_LEN];
        for slot in name.iter_mut().rev() {
            *slot = ALPHABET[(index % ALPHABET_LEN) as usize];
            index /= ALPHABET_LEN;
        }
        name
    }

    /// Descend into the subfolder identified by `handle` (host-visible handle;
    /// normalized internally). After this, [`file_contents`](Self::file_contents)
    /// returns the bytes for the new, deeper path.
    pub fn enter(&mut self, handle: u32) {
        self.append_output(Self::normalize(handle));
    }

    /// Bytes of the `file` object in the current folder.
    pub fn file_contents(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    // --- ported buffer arithmetic (mirrors the reference C verbatim) ---

    /// Descend one folder: `index = index * DIR_OBJECTS + handle`, performed in
    /// the per-byte "+1" domain so leading null bytes round-trip cleanly.
    fn append_output(&mut self, handle: u32) {
        self.bytes_inc();
        self.multiply(DIR_OBJECTS); // == HANDLE_COUNT - 1
        self.add(handle);
        self.bytes_dec();
    }

    /// `number += value` (value treated as base-256, little-endian).
    fn add(&mut self, mut value: u32) {
        let mut index = 0usize;
        let mut carry = 0u32;
        while value != 0 || carry != 0 {
            let digit = (value & 0xFF) + self.buf[index] as u32 + carry;
            self.buf[index] = (digit & 0xFF) as u8;
            carry = digit >> 8;
            value >>= 8;
            index += 1;
            if index > self.len {
                self.buf[index] = 0;
                self.len = index;
            }
        }
    }

    /// `number *= value`.
    fn multiply(&mut self, value: u32) {
        let mut index = 0usize;
        let mut carry = 0u32;
        while index < self.len || carry != 0 {
            let digit = self.buf[index] as u32 * value + carry;
            self.buf[index] = (digit & 0xFF) as u8;
            carry = digit >> 8;
            index += 1;
            if index > self.len {
                self.buf[index] = 0;
                self.len = index;
            }
        }
    }

    /// Add 1 to every byte position (with carry): converts a raw byte buffer to
    /// a leading-zero-free base-256 number it can do arithmetic on.
    fn bytes_inc(&mut self) {
        for i in 0..self.len {
            let mut j = i;
            loop {
                if self.buf[j] == 255 {
                    self.buf[j] = 0;
                } else {
                    self.buf[j] += 1;
                    break;
                }
                j += 1;
                if j > self.len {
                    self.buf[j] = 0;
                    self.len = j;
                }
            }
        }
    }

    /// Inverse of [`bytes_inc`](Self::bytes_inc): subtract 1 from every byte
    /// position (with borrow), restoring the raw byte buffer.
    fn bytes_dec(&mut self) {
        if self.len == 0 {
            return;
        }
        for i in 0..self.len - 1 {
            let mut j = i;
            loop {
                if self.buf[j] == 0 {
                    self.buf[j] = 255;
                } else {
                    self.buf[j] -= 1;
                    break;
                }
                j += 1;
            }
        }
        if self.buf[self.len - 1] == 0 {
            self.len -= 1;
        } else {
            self.buf[self.len - 1] -= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use num_bigint::BigUint;
    use num_traits::{ToPrimitive, Zero};
    use std::vec::Vec;

    /// Independent oracle: the resolver algorithm computed with a real bigint.
    /// `handles` are normalized subfolder handles (`1..=DIR_OBJECTS`).
    fn oracle(handles: &[u32]) -> Vec<u8> {
        let objects = BigUint::from(DIR_OBJECTS);
        let mut index = BigUint::zero();
        for &h in handles {
            // dir_name(h) decodes to segment value (h - 1); resolver adds +1.
            index = index * &objects + BigUint::from(h - 1) + 1u32;
        }
        let mut bytes = Vec::new();
        while !index.is_zero() {
            index -= 1u32;
            bytes.push((&index % 256u32).to_u8().unwrap());
            index /= 256u32;
        }
        bytes
    }

    fn walk(handles: &[u32]) -> Vec<u8> {
        let mut fs = Babel::new();
        for &h in handles {
            fs.enter(h);
        }
        fs.file_contents().to_vec()
    }

    #[test]
    fn root_file_is_empty() {
        assert_eq!(Babel::new().file_contents(), &[] as &[u8]);
        assert_eq!(oracle(&[]), Vec::<u8>::new());
    }

    #[test]
    fn single_level_matches_oracle() {
        for h in 1..=DIR_OBJECTS {
            assert_eq!(walk(&[h]), oracle(&[h]), "handle {h}");
        }
    }

    #[test]
    fn deep_walks_match_oracle() {
        let cases: &[&[u32]] = &[
            &[1],
            &[1, 1],
            &[1, 1, 1, 1, 1],
            &[DIR_OBJECTS],
            &[DIR_OBJECTS, DIR_OBJECTS, DIR_OBJECTS],
            &[42, 1000, 4900, 7, 70, 71],
            &[1, 4900, 1, 4900, 1, 4900],
        ];
        for c in cases {
            assert_eq!(walk(c), oracle(c), "{c:?}");
        }
    }

    #[test]
    fn handle_normalization() {
        // Depth offsets must collapse onto canonical handles.
        assert_eq!(Babel::normalize(1), 1);
        assert_eq!(Babel::normalize(HANDLE_COUNT), FILE_HANDLE);
        assert_eq!(Babel::normalize(HANDLE_COUNT + 1), 1);
        assert!(Babel::is_file(HANDLE_COUNT));
        assert!(Babel::is_file(2 * HANDLE_COUNT));
        assert!(!Babel::is_file(1));
    }

    #[test]
    fn dir_names_are_two_chars_in_alphabet() {
        for h in [1u32, 2, 70, 71, 4900] {
            let name = Babel::dir_name(h);
            assert_eq!(name.len(), NAME_LEN);
            assert!(name.iter().all(|c| ALPHABET.contains(c)), "handle {h}");
        }
        // First subfolder is "AA", last is "++".
        assert_eq!(&Babel::dir_name(1), b"AA");
        assert_eq!(&Babel::dir_name(DIR_OBJECTS), b"++");
    }

    #[test]
    fn navigating_to_a_known_files_path_yields_its_bytes() {
        // Pick arbitrary bytes, derive the handle path the way the resolver
        // would, then walk it and confirm the file holds the original bytes.
        let cases: &[&[u8]] = &[b"A", b"hi", &[0, 0, 0], &[255, 128, 1]];
        for &case in cases {
            let bytes = case.to_vec();
            // bytes -> bigint index (bijective base-256, little-endian)
            let mut index = BigUint::zero();
            for &b in bytes.iter().rev() {
                index = index * 256u32 + (BigUint::from(b) + 1u32);
            }
            // index -> handle path (bijective base-DIR_OBJECTS), MSB first
            let objects = BigUint::from(DIR_OBJECTS);
            let mut handles = Vec::new();
            while !index.is_zero() {
                index -= 1u32;
                let seg = (&index % &objects).to_u32().unwrap();
                handles.push(seg + 1); // segment value -> subfolder handle
                index /= &objects;
            }
            handles.reverse();
            assert_eq!(walk(&handles), bytes);
        }
    }
}
