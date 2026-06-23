use clap::Parser;
use num_bigint::BigUint;
use num_traits::{ToPrimitive, Zero};
use std::path::PathBuf;
use std::process::ExitCode;

const BABEL_MAX_NAME_LENGTH: usize = 2;
// Must stay 70 to match the `babel-usb` reference filesystem layout, even though
// ALPHABET has 74 entries. Only the first BABEL_ALPHABET_LENGTH chars are used.
const BABEL_ALPHABET_LENGTH: usize = 70;
const BABEL_DIRECTORY_OBJECTS: usize = BABEL_ALPHABET_LENGTH.pow(BABEL_MAX_NAME_LENGTH as u32);

const ALPHABET: [char; BABEL_ALPHABET_LENGTH] = [
    'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I', 'J', 'K', 'L', 'M', 'N', 'O', 'P', 'Q', 'R', 'S',
    'T', 'U', 'V', 'W', 'X', 'Y', 'Z', 'a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j', 'k', 'l',
    'm', 'n', 'o', 'p', 'q', 'r', 's', 't', 'u', 'v', 'w', 'x', 'y', 'z', '0', '1', '2', '3', '4',
    '5', '6', '7', '8', '9', '!', ' ', '&', '(', ')', '-', '_', '+',
];

/// Get path for any file
#[derive(Parser)]
#[command(version, about, long_about = None)]
struct Cli {
    /// Example file to search
    file: PathBuf,
}

/// Encode file bytes into a Library-of-Babel path.
///
/// index = sum_i (byte_i + 1) * 256^i  (bijective base-256, little-endian),
/// then index is rendered as nested directory names in bijective base-N
/// where N = BABEL_DIRECTORY_OBJECTS.
fn path_for_bytes(bytes: &[u8]) -> String {
    // Horner over reversed bytes: O(n) bigint mults instead of O(n) pows.
    let mut index = BigUint::ZERO;
    for byte in bytes.iter().rev() {
        index = index * 256u32 + (BigUint::from(*byte) + 1u32);
    }

    let big_objects = BigUint::from(BABEL_DIRECTORY_OBJECTS);
    let big_alpha = BigUint::from(BABEL_ALPHABET_LENGTH);

    // First segment produced is the rightmost (least significant); collect then reverse.
    let mut segments: Vec<String> = Vec::new();
    while !index.is_zero() {
        index -= 1u32;
        let mut handle = &index % &big_objects;
        let mut name = ['\0'; BABEL_MAX_NAME_LENGTH];
        for slot in name.iter_mut().rev() {
            let idx = (&handle % &big_alpha).to_usize().unwrap();
            *slot = ALPHABET[idx];
            handle /= &big_alpha;
        }
        segments.push(name.iter().collect());
        index /= &big_objects;
    }

    segments.reverse();
    let mut path = String::with_capacity(segments.len() * (BABEL_MAX_NAME_LENGTH + 1));
    for seg in &segments {
        path.push('/');
        path.push_str(seg);
    }
    path
}

/// Inverse of [`path_for_bytes`]. Returns the original bytes, or `None` if the
/// path contains chars outside the alphabet or malformed segments.
fn bytes_for_path(path: &str) -> Option<Vec<u8>> {
    let big_objects = BigUint::from(BABEL_DIRECTORY_OBJECTS);

    // Segments left-to-right are most significant first.
    let mut index = BigUint::ZERO;
    for seg in path.split('/').filter(|s| !s.is_empty()) {
        let chars: Vec<char> = seg.chars().collect();
        if chars.len() != BABEL_MAX_NAME_LENGTH {
            return None;
        }
        let mut segval = 0usize;
        for c in chars {
            let pos = ALPHABET[..BABEL_ALPHABET_LENGTH]
                .iter()
                .position(|&a| a == c)?;
            segval = segval * BABEL_ALPHABET_LENGTH + pos;
        }
        index = index * &big_objects + BigUint::from(segval) + 1u32;
    }

    // Bijective base-256 decode, little-endian.
    let mut bytes = Vec::new();
    while !index.is_zero() {
        index -= 1u32;
        let byte = (&index % 256u32).to_u8().unwrap();
        bytes.push(byte);
        index /= 256u32;
    }
    Some(bytes)
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    let bytes = match std::fs::read(&cli.file) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("Cannot read \"{}\": {}", cli.file.display(), e);
            return ExitCode::FAILURE;
        }
    };

    println!("{}", path_for_bytes(&bytes));
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_input_is_empty_path() {
        assert_eq!(path_for_bytes(&[]), "");
        assert_eq!(bytes_for_path("").unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn single_byte_roundtrips() {
        for b in 0u8..=255 {
            let path = path_for_bytes(&[b]);
            assert_eq!(bytes_for_path(&path).unwrap(), vec![b], "byte {b}");
        }
    }

    #[test]
    fn multibyte_roundtrips() {
        let cases: &[&[u8]] = &[
            b"A",
            b"hello world",
            b"infy-usb",
            &[0, 0, 0],
            &[255, 255, 255, 255],
            &[0, 255, 1, 254, 128],
        ];
        for case in cases {
            let path = path_for_bytes(case);
            assert_eq!(bytes_for_path(&path).unwrap().as_slice(), *case, "{case:?}");
        }
    }

    #[test]
    fn path_shape_is_well_formed() {
        let path = path_for_bytes(b"hi");
        assert!(path.starts_with('/'));
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            assert_eq!(seg.chars().count(), BABEL_MAX_NAME_LENGTH);
        }
    }

    #[test]
    fn invalid_path_rejected() {
        assert!(bytes_for_path("/A").is_none()); // wrong segment length
        assert!(bytes_for_path("/~~").is_none()); // char outside alphabet
    }
}
