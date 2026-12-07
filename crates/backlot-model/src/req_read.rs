//! Paging for the `read` request: a view's full text travels in pages
//! that each fit the ack's [`MAX_RESULT_BYTES`] cap once JSON-escaped.

use serde::{Deserialize, Serialize};

use crate::req_wire::MAX_RESULT_BYTES;

/// The most raw bytes one page carries before escaping is weighed.
pub const PAGE_BYTES: usize = 32 * 1024;

/// The most pages a client fetches for one view (8 MiB of text at the
/// full page size) before it gives up.
pub const MAX_PAGES: usize = 256;

/// One page of a `read` view: `text` starts at byte `offset` of the
/// view's full text, `total` is that text's length in bytes and `etag`
/// names its content, so a client that sees the tag change mid-read
/// starts over instead of stitching two versions together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadPage {
    pub text: String,
    pub offset: u64,
    pub total: u64,
    pub etag: String,
}

/// The page of `full` starting at byte `offset`. A page ends on a char
/// boundary and shrinks until its JSON form leaves room in the ack for
/// the other fields. An offset past the end or inside a character is
/// refused.
pub fn page(full: &str, offset: u64) -> Result<ReadPage, String> {
    let total = full.len();
    let start = usize::try_from(offset).map_err(|_| "offset out of range".to_string())?;
    if start > total || !full.is_char_boundary(start) {
        return Err(format!("offset {offset} is not a page start of this view"));
    }
    let budget = MAX_RESULT_BYTES - 1024;
    let mut end = floor_boundary(full, (start + PAGE_BYTES).min(total));
    while end > start && escaped_len(&full[start..end]) > budget {
        end = floor_boundary(full, start + (end - start) / 2);
    }
    if end == start && start < total {
        // One character always fits: the budget is far above any escape.
        end = ceil_boundary(full, start + 1);
    }
    Ok(ReadPage {
        text: full[start..end].to_string(),
        offset,
        total: total as u64,
        etag: etag(full),
    })
}

/// A content tag for `full`: 64-bit FNV-1a in hex, plus the length.
pub fn etag(full: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in full.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}-{}", full.len())
}

fn escaped_len(text: &str) -> usize {
    serde_json::to_string(text).map_or(usize::MAX, |s| s.len())
}

fn floor_boundary(text: &str, mut at: usize) -> usize {
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

fn ceil_boundary(text: &str, mut at: usize) -> usize {
    while at < text.len() && !text.is_char_boundary(at) {
        at += 1;
    }
    at
}
