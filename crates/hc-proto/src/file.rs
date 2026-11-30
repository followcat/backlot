// Derived from herdr-core schema/hc.openrpc.json (Apache-2.0).

//! `file.read` / `file.write`: read or write one text file here or on a
//! machine (`on`). Both cap the payload at 8 MB; [`file.write`] takes
//! its bytes base64 and a missing folder is created for it. Unlike
//! `machine.exec`, neither has a mode: an executable written this way
//! needs a separate `chmod`.

use serde::{Deserialize, Serialize};

use crate::base64;

/// The most raw bytes one `file.read` returns or one `file.write`
/// carries — the core's own cap.
pub const FILE_CAP: usize = 8 << 20;

/// Read one text file, here or on a machine.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct FileReadParams {
    /// Read it on another machine (`machine.list` names it); `None` is
    /// the core's own host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
    /// The file: absolute, or from `cwd`.
    pub path: String,
    /// Where a relative `path` starts; `None` is the core's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// The first line to give, from 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
    /// At most this many lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
}

/// What one `file.read` gave: the text (line ends kept) and the line
/// window it covers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileReadResult {
    /// The lines as they are in the file, line ends kept.
    pub text: String,
    /// The first and last line given (last < first: none).
    #[serde(default)]
    pub first: u64,
    #[serde(default)]
    pub last: u64,
    /// Lines in the file.
    #[serde(default)]
    pub lines: u64,
}

/// Write one file, here or on a machine.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct FileWriteParams {
    /// Write it on another machine (`machine.list` names it); `None` is
    /// the core's own host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
    /// The file: absolute, or from `cwd`.
    pub path: String,
    /// Where a relative `path` starts; `None` is the core's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Its new content, base64, at most [`FILE_CAP`] raw bytes.
    pub data: String,
}

impl FileWriteParams {
    /// Params carrying `body` as base64. A body over [`FILE_CAP`] is a
    /// caller error the stage never makes for a role file.
    pub fn new(on: Option<String>, path: String, body: &[u8]) -> FileWriteParams {
        FileWriteParams {
            on,
            path,
            cwd: None,
            data: base64::encode(body),
        }
    }
}

/// What one `file.write` gave: where it landed and how many bytes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileResult {
    /// The file written, absolute.
    pub path: String,
    /// Its size in bytes.
    #[serde(default)]
    pub bytes: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_carries_base64_and_decodes_back() {
        let p = FileWriteParams::new(Some("host-b".into()), "/home/user/x".into(), b"hi\n");
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(v["on"], "host-b");
        assert_eq!(v["path"], "/home/user/x");
        assert_eq!(
            base64::decode(v["data"].as_str().unwrap()).unwrap(),
            b"hi\n"
        );
    }

    #[test]
    fn a_read_omits_an_empty_window() {
        let p = FileReadParams {
            on: None,
            path: "/home/user/x".into(),
            cwd: None,
            offset: None,
            limit: None,
        };
        let v = serde_json::to_value(&p).unwrap();
        assert!(v.get("on").is_none());
        assert!(v.get("offset").is_none());
    }
}
