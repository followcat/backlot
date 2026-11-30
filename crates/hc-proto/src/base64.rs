//! Standard-alphabet base64 with padding, kept local so the crate
//! carries no extra dependency. `machine.exec` carries `stdout` and
//! `stderr` this way; [`decode`] is the client-side half.

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Encode bytes as standard base64 with padding.
pub fn encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(n >> 18) as usize & 0x3f] as char);
        out.push(ALPHABET[(n >> 12) as usize & 0x3f] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 0x3f] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 0x3f] as char
        } else {
            '='
        });
    }
    out
}

fn value(byte: u8) -> Option<u32> {
    match byte {
        b'A'..=b'Z' => Some(u32::from(byte - b'A')),
        b'a'..=b'z' => Some(u32::from(byte - b'a' + 26)),
        b'0'..=b'9' => Some(u32::from(byte - b'0' + 52)),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Decode standard base64 with padding, `None` on any malformed input.
pub fn decode(text: &str) -> Option<Vec<u8>> {
    let bytes: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        let pad = chunk.iter().filter(|b| **b == b'=').count();
        let data_len = chunk.len() - pad;
        if data_len < 2 || pad > 2 || (pad > 0 && chunk.len() != 4) {
            return None;
        }
        let n: u32 = chunk[..data_len]
            .iter()
            .try_fold(0u32, |acc, b| value(*b).map(|v| (acc << 6) | v))?;
        let shifted = n << (6 * (4 - data_len));
        out.extend(shifted.to_be_bytes()[1..data_len].iter());
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_bytes() {
        for bytes in [
            b"".as_slice(),
            b"f",
            b"fo",
            b"foo",
            b"a git status\n",
            &[0u8; 7],
            &[255u8; 5],
        ] {
            let encoded = encode(bytes);
            assert_eq!(decode(&encoded).as_deref(), Some(bytes), "{encoded}");
        }
    }

    #[test]
    fn decodes_known_vectors() {
        assert_eq!(decode("Zg==").as_deref(), Some(b"f".as_slice()));
        assert_eq!(decode("Zm9v").as_deref(), Some(b"foo".as_slice()));
        assert_eq!(decode(" Z m 8 = ").as_deref(), Some(b"fo".as_slice()));
    }

    #[test]
    fn rejects_malformed() {
        for bad in ["!", "Z", "====", "Zg===", "Z==="] {
            assert_eq!(decode(bad), None, "{bad}");
        }
    }
}
