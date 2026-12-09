//! Telemetry tokenizer detecting `backlot ... status` invocations in hook commands.
//! Kept tolerant of unclosed quotes for non-enforcing telemetry (`is_status`).

fn split_shell_segments(cmd: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let (mut squote, mut dquote, mut escaped) = (false, false, false);
    for (idx, ch) in cmd.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if squote {
            if ch == '\'' {
                squote = false;
            }
            continue;
        }
        if dquote {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                dquote = false;
            }
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '\'' => squote = true,
            '"' => dquote = true,
            ';' | '|' | '&' | '\n' => {
                out.push(&cmd[start..idx]);
                start = idx + ch.len_utf8();
            }
            _ => {}
        }
    }
    out.push(&cmd[start..]);
    out
}

fn tokenize_segment(seg: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_tok = false;
    let (mut squote, mut dquote, mut escaped) = (false, false, false);
    for ch in seg.chars() {
        if escaped {
            cur.push(ch);
            in_tok = true;
            escaped = false;
            continue;
        }
        if squote {
            if ch == '\'' {
                squote = false;
            } else {
                cur.push(ch);
            }
            in_tok = true;
            continue;
        }
        if dquote {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                dquote = false;
            } else {
                cur.push(ch);
            }
            in_tok = true;
            continue;
        }
        if ch.is_ascii_whitespace() {
            if in_tok {
                tokens.push(std::mem::take(&mut cur));
                in_tok = false;
            }
        } else if ch == '\\' {
            escaped = true;
            in_tok = true;
        } else if ch == '\'' {
            squote = true;
            in_tok = true;
        } else if ch == '"' {
            dquote = true;
            in_tok = true;
        } else {
            cur.push(ch);
            in_tok = true;
        }
    }
    if in_tok {
        tokens.push(cur);
    }
    tokens
}

fn is_env_assignment(tok: &str) -> bool {
    let Some((key, _)) = tok.split_once('=') else {
        return false;
    };
    let bytes = key.as_bytes();
    !bytes.is_empty()
        && !bytes[0].is_ascii_digit()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
}

fn segment_invokes_backlot_status(seg: &str) -> bool {
    let tokens = tokenize_segment(seg);
    let mut i = 0;
    while tokens.get(i).is_some_and(|t| is_env_assignment(t)) {
        i += 1;
    }
    if tokens.get(i).map(String::as_str) == Some("env") {
        i += 1;
        while tokens.get(i).is_some_and(|t| is_env_assignment(t)) {
            i += 1;
        }
    }
    let Some(cmd_word) = tokens.get(i) else {
        return false;
    };
    if cmd_word.rsplit('/').next() != Some("backlot") {
        return false;
    }
    i += 1;
    while let Some(tok) = tokens.get(i).map(String::as_str) {
        if matches!(
            tok,
            "--all" | "--json" | "-h" | "--help" | "-V" | "--version"
        ) {
            i += 1;
        } else if matches!(tok, "--studio" | "--state-dir" | "--dir") {
            i += 2;
        } else if ["--studio=", "--state-dir=", "--dir="]
            .iter()
            .any(|p| tok.starts_with(p))
        {
            i += 1;
        } else {
            break;
        }
    }
    tokens.get(i).map(String::as_str) == Some("status")
}

/// Returns `true` when any command segment in `cmd` invokes `backlot ... status`.
pub(crate) fn command_invokes_backlot_status(cmd: &str) -> bool {
    split_shell_segments(cmd)
        .into_iter()
        .any(segment_invokes_backlot_status)
}
