// Derived from herdr-core schema/hc.openrpc.json (Apache-2.0).

//! `machine.exec`: run a program here or on a machine, as argv and no
//! shell (or a `sh -c` line), bounded by a timeout. `stdout` and
//! `stderr` arrive base64; [`ExecResult::stdout_bytes`] and
//! [`ExecResult::stderr_bytes`] decode them, and `timed_out` or
//! `truncated` is a failure the caller must not read as success.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::base64;

/// Where and how to run one program.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ExecParams {
    /// Run it on another machine (`machine.list` names it); `None` is
    /// the core's own host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
    /// Program and arguments, run as given (no shell).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub argv: Vec<String>,
    /// A shell line (`sh -c`) instead of `argv`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
    /// Working directory; `None` is the core's (a machine's home).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Set on top of the core's environment, key=value.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Seconds before it and everything it started are ended (default
    /// 60, at most 600).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout: Option<f64>,
    /// Base64 stdin written to the child process (at most 8 MB raw).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
}

/// What one `machine.exec` produced.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecResult {
    /// What it wrote, base64: the first 8 MB.
    pub stdout: String,
    /// What it wrote, base64: the first 1 MB.
    pub stderr: String,
    /// Its exit code; `None` when a signal ended it.
    #[serde(default)]
    pub code: Option<i32>,
    /// The signal that ended it (Unix), when one did.
    #[serde(default)]
    pub signal: Option<i32>,
    /// It ran out of time and was ended: the output is what came so far.
    #[serde(default)]
    pub timed_out: bool,
    /// It wrote more than was kept (it still ran to its end).
    #[serde(default)]
    pub truncated: bool,
    /// How long it ran, in milliseconds.
    #[serde(default)]
    pub ms: u64,
}

impl ExecResult {
    /// `stdout` decoded. `None` when the base64 is malformed.
    pub fn stdout_bytes(&self) -> Option<Vec<u8>> {
        base64::decode(&self.stdout)
    }

    /// `stderr` decoded. `None` when the base64 is malformed.
    pub fn stderr_bytes(&self) -> Option<Vec<u8>> {
        base64::decode(&self.stderr)
    }

    /// `stdout` as text. `None` when the base64 or the text is malformed.
    pub fn stdout_text(&self) -> Option<String> {
        String::from_utf8(self.stdout_bytes()?).ok()
    }

    /// `stderr` as text. `None` when the base64 or the text is malformed.
    pub fn stderr_text(&self) -> Option<String> {
        String::from_utf8(self.stderr_bytes()?).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_params_input_serializes_only_when_present() {
        let bare = ExecParams {
            argv: vec!["true".into()],
            ..Default::default()
        };
        let bare_json = serde_json::to_value(&bare).unwrap();
        assert!(bare_json.get("input").is_none(), "{bare_json}");

        let with_input = ExecParams {
            on: Some("host-b".into()),
            argv: vec!["sh".into(), "-c".into(), "cat > \"$1\"".into()],
            input: Some(crate::base64::encode(b"payload")),
            ..Default::default()
        };
        let json = serde_json::to_value(&with_input).unwrap();
        assert_eq!(json["input"], crate::base64::encode(b"payload"));
        let decoded: ExecParams = serde_json::from_value(json).unwrap();
        assert_eq!(decoded, with_input);
    }
}
