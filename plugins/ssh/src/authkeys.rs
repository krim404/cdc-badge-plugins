//! \file
//! \brief `authorized_keys` lines of SSH public key blobs, and the base64 they
//! use.

use alloc::string::String;

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const PAD: char = '=';

/// \brief Standard base64 (RFC 4648) with padding.
pub fn base64(data: &[u8]) -> String {
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(B64[(n >> (18 - 6 * i) & 0x3F) as usize] as char);
            } else {
                out.push(PAD);
            }
        }
    }
    out
}

/// \brief Algorithm name, the first string of an SSH public key blob.
pub fn algorithm(blob: &[u8]) -> Option<&str> {
    let len = u32::from_be_bytes(blob.get(..4)?.try_into().ok()?) as usize;
    core::str::from_utf8(blob.get(4..4 + len)?).ok()
}

/// \brief `authorized_keys` line of an SSH public key blob: algorithm, base64
/// blob, `comment`; `None` for a blob without an algorithm name.
pub fn line(blob: &[u8], comment: &str) -> Option<String> {
    Some(alloc::format!(
        "{} {} {comment}",
        algorithm(blob)?,
        base64(blob)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_vectors() {
        for (input, want) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(input.as_bytes()), want);
        }
    }

    #[test]
    fn authorized_keys_line() {
        // Blob: string "ssh-ed25519", string of the 32 bytes 0x00..0x1f.
        let mut blob = alloc::vec::Vec::new();
        blob.extend_from_slice(&11u32.to_be_bytes());
        blob.extend_from_slice(b"ssh-ed25519");
        blob.extend_from_slice(&32u32.to_be_bytes());
        blob.extend((0u8..32).collect::<alloc::vec::Vec<_>>());
        assert_eq!(
            line(&blob, "c").unwrap(),
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAABAgMEBQYHCAkKCwwNDg8QERITFBUWFxgZGhscHR4f c"
        );
        assert_eq!(line(&[0, 0, 0, 9, b'x'], "c"), None);
    }
}
