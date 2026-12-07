//! Read-only viewer dispatch helpers and server transport capping.

use std::path::Path;

use backlot_model::req_results::ViewerTextResult;
use backlot_model::req_wire::MAX_RESULT_BYTES;
use serde_json::Value;

use crate::cli::{self, Fail};

const TRUNCATED_MARK: &str = "\n\n[truncated at 64 KiB for server transport]";

pub(crate) fn hollywood_show(base: &Path, seq: u64) -> Result<Value, Fail> {
    result_value(capped_text(crate::hwood_show::show_on(base, seq)?)?)
}

pub(crate) fn report_show(base: &Path, studio: String, file: String) -> Result<Value, Fail> {
    let studio = cli::check_studio_name(&studio)?;
    let text = crate::hwood_read::report_show_on(base, &studio, Path::new(&file))?;
    result_value(capped_text(text)?)
}

pub(crate) fn records(
    base: &Path,
    studio: Option<String>,
    json: bool,
    all: bool,
    kind: Option<String>,
) -> Result<Value, Fail> {
    if all && studio.is_some() {
        return Err(Fail::usage("--all and --studio do not mix"));
    }
    let studio = studio.as_deref().map(cli::check_studio_name).transpose()?;
    let text = crate::hwood_read::records_on(base, studio.as_deref(), json, all, kind.as_deref())?;
    let result = if json {
        capped_json_array(text)?
    } else {
        capped_text(text)?
    };
    result_value(result)
}

fn result_value(result: ViewerTextResult) -> Result<Value, Fail> {
    serde_json::to_value(result).map_err(|e| Fail::refused(format!("viewer result encode: {e}")))
}

fn serialized_len(text: &str, truncated: bool) -> usize {
    serde_json::to_vec(&ViewerTextResult {
        text: text.to_owned(),
        truncated,
    })
    .map(|v| v.len())
    .unwrap_or(usize::MAX)
}

fn fits(text: &str, truncated: bool) -> bool {
    serialized_len(text, truncated) <= MAX_RESULT_BYTES
}

fn capped_text(text: String) -> Result<ViewerTextResult, Fail> {
    if fits(&text, false) {
        return Ok(ViewerTextResult {
            text,
            truncated: false,
        });
    }

    let mut lo = 0usize;
    let mut hi = text.len();
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let end = floor_char_boundary(&text, mid);
        let candidate = format!("{}{TRUNCATED_MARK}", &text[..end]);
        if fits(&candidate, true) {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let end = floor_char_boundary(&text, lo);
    let mut out = text[..end].to_owned();
    out.push_str(TRUNCATED_MARK);
    if !fits(&out, true) {
        return Err(Fail::refused(
            "viewer text cannot fit the server result cap",
        ));
    }
    Ok(ViewerTextResult {
        text: out,
        truncated: true,
    })
}

fn floor_char_boundary(text: &str, mut at: usize) -> usize {
    while at > 0 && !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

fn capped_json_array(text: String) -> Result<ViewerTextResult, Fail> {
    if fits(&text, false) {
        return Ok(ViewerTextResult {
            text,
            truncated: false,
        });
    }
    let mut value: Value = serde_json::from_str(&text)
        .map_err(|e| Fail::refused(format!("records json is malformed before capping: {e}")))?;
    let mut candidate = serde_json::to_string_pretty(&value)
        .map_err(|e| Fail::refused(format!("records json encode: {e}")))?;
    while !fits(&candidate, true) {
        if !drop_trailing_json_item(&mut value) {
            return Err(Fail::refused(
                "records json cannot fit the server result cap",
            ));
        }
        candidate = serde_json::to_string_pretty(&value)
            .map_err(|e| Fail::refused(format!("records json encode: {e}")))?;
    }
    Ok(ViewerTextResult {
        text: candidate,
        truncated: true,
    })
}

fn drop_trailing_json_item(value: &mut Value) -> bool {
    match value {
        Value::Array(rows) => rows.pop().is_some(),
        Value::Object(map) => {
            for child in map.values_mut().rev() {
                if drop_trailing_json_item(child) {
                    return true;
                }
            }
            false
        }
        _ => false,
    }
}
