//! The pi runner permission hook (`AD-10` / `t17`): builds `pi-hook.sh` by
//! keeping `cline_hook`'s path/payload/rule framework while replacing the
//! `run_commands` classifier branch so unruled shell commands delegate to
//! `backlot hook pi`.

use backlot_model::event::CheckDecl;

use super::cline_hook::{Spec, script as cline_script, script_readonly as cline_script_readonly};
use super::cline_hook_awk::SEGMENTS;
use super::policy::RoleGrants;
use super::profile::Profile;

const RUN_START: &str = "if [ \"$name\" = run_commands ]; then\n";
const RUN_END: &str = "if [ \"$name\" = read_files ]; then\n";

const PI_RUN_COMMANDS: &str = r#"if [ "$name" = run_commands ]; then
    list=$(pick '(^|\.)commands\[[0-9]+\]$')
    [ -n "$list" ] || deny "$name" tool ""
    bad=
    need_backlot=
    saw=
    old=$IFS
    set -f
    IFS='
'
    for one in $list; do
        segs=$(printf '%s' "$one" | awk '@@SEGMENTS@@')
        case "$segs" in
            '') continue ;;
            *@@REFUSE@@*)
                hole3_blocked "$one" && { bad=$one; continue; }
                args_leak "$one" && { bad=$one; continue; }
                need_backlot=1
                saw=1
                continue
                ;;
        esac
        for seg in $segs; do
            while case "$seg" in ' '*|'	'*) seg=${seg#?}; true ;; *) false ;; esac; do :; done
            while case "$seg" in *' '|*'	') seg=${seg%?}; true ;; *) false ;; esac; do :; done
            [ -n "$seg" ] || continue
            hole3_blocked "$seg" && { bad=$seg; continue; }
            args_leak "$seg" && { bad=$seg; continue; }
            saw=1
            if [ "$role" = hollywood ] && rule_allowed "$seg"; then :; else need_backlot=1; fi
        done
    done
    set +f
    IFS=$old
    [ -z "$bad" ] || deny "$name" command "$bad"
    [ -n "$saw" ] || deny "$name" tool ""
    first=$(printf '%s' "$list" | tr '\037' '\n' | head -n 1)
    if [ -n "$need_backlot" ]; then
        if bl=$(command -v backlot 2>/dev/null); then
            out=$(printf '%s' "$input" | "$bl" hook @@RUNNER@@ --worktree "$worktree" --file "$signals"@@HOOK_FLAGS@@ 2>/dev/null)
            rc=$?
            if [ "$rc" -eq 0 ] && [ -n "$out" ]; then
                verdict_line=$(printf '%s\n' "$out" | awk '@@VERDICT_AWK@@')
                case "$verdict_line" in
                    ALLOW\ *)
                        record allow "$name" command "$first"
                        printf '%s\n' "${verdict_line#ALLOW }"
                        exit 0
                        ;;
                    ASK\ *)
                        record ask "$name" command "$first"
                        printf '%s\n' "${verdict_line#ASK }"
                        exit 0
                        ;;
                    DENY\ *)
                        record cancel "$name" command "$first"
                        printf '%s\n' "${verdict_line#DENY }"
                        exit 0
                        ;;
                esac
            fi
        fi
        deny "$name" command "$first"
    fi
    allow "$name" command "$first"
fi

"#;

/// Allowed shell rule prefixes for `pi-hook.sh`: only `hollywood` keeps its
/// exact overseer allowlist in `pi-hook.sh`; every other role delegates all
/// `run_commands` to `backlot hook pi` so `--readonly`, exact `[[checks]]`,
/// `pinned_cargo_refusal`, and read-root checks always run.
pub(crate) fn allow_commands_for(role: &str, checks: &[CheckDecl], readonly: bool) -> Vec<String> {
    let profile = if readonly {
        Profile::Readonly
    } else {
        Profile::Standard
    };
    render_allow_commands(&RoleGrants::for_role(role, checks, profile))
}

/// Render the grants as the bare strings `pi-hook.sh` embeds. Non-hollywood
/// roles return an empty list so `pi-hook.sh` never short-circuits via prefix
/// matching and always delegates to `backlot hook pi`.
pub(crate) fn render_allow_commands(grants: &RoleGrants) -> Vec<String> {
    if let Some(commands) = grants.hollywood {
        return commands.iter().map(|c| (*c).to_string()).collect();
    }
    Vec::new()
}

const VERDICT_AWK: &str = r#"
function skip_ws(   c) {
    while (JP <= JN) {
        c = substr(JS, JP, 1)
        if (c == " " || c == "\t") JP++
        else break
    }
}
function scan_str(   start, c, esc, h) {
    if (substr(JS, JP, 1) != "\"") return 0
    start = JP
    JP++
    while (JP <= JN) {
        c = substr(JS, JP, 1)
        if (c == "\"") {
            JP++
            TOK_RAW = substr(JS, start, JP - start)
            return 1
        }
        if (c == "\\") {
            JP++
            if (JP > JN) return 0
            esc = substr(JS, JP, 1)
            if (esc == "\"" || esc == "\\" || esc == "/" || esc == "b" || esc == "f" || esc == "n" || esc == "r" || esc == "t") {
                JP++
                continue
            }
            if (esc == "u") {
                if (JP + 4 > JN) return 0
                h = substr(JS, JP + 1, 4)
                if (h !~ /^[0-9A-Fa-f][0-9A-Fa-f][0-9A-Fa-f][0-9A-Fa-f]$/) return 0
                JP += 5
                continue
            }
            return 0
        }
        if (c ~ /[\001-\037]/) return 0
        JP++
    }
    return 0
}
function scan_val(   rest, nlen) {
    skip_ws()
    if (JP > JN) return 0
    if (substr(JS, JP, 1) == "\"") {
        if (!scan_str()) return 0
        VTYPE = "str"
        return 1
    }
    rest = substr(JS, JP)
    if (substr(rest, 1, 4) == "true" && (length(rest) == 4 || substr(rest, 5, 1) ~ /[ \t,}]/)) {
        JP += 4; TOK_RAW = "true"; VTYPE = "bool"; return 1
    }
    if (substr(rest, 1, 5) == "false" && (length(rest) == 5 || substr(rest, 6, 1) ~ /[ \t,}]/)) {
        JP += 5; TOK_RAW = "false"; VTYPE = "bool"; return 1
    }
    if (substr(rest, 1, 4) == "null" && (length(rest) == 4 || substr(rest, 5, 1) ~ /[ \t,}]/)) {
        JP += 4; TOK_RAW = "null"; VTYPE = "null"; return 1
    }
    if (match(rest, /^-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?/)) {
        nlen = RLENGTH
        if (nlen == length(rest) || substr(rest, nlen + 1, 1) ~ /[ \t,}]/) {
            JP += nlen; TOK_RAW = substr(rest, 1, nlen); VTYPE = "num"; return 1
        }
    }
    return 0
}
function str_nonempty(raw,   inner) {
    if (length(raw) < 3) return 0
    inner = substr(raw, 2, length(raw) - 2)
    return inner !~ /^[ \t]*$/
}
function parse_obj(   key, seen, sep) {
    JN = length(JS)
    JP = 1
    if (JN == 0) return 0
    if (substr(JS, JP, 1) != "{") return 0
    JP++
    skip_ws()
    if (JP > JN || substr(JS, JP, 1) == "}") return 0
    while (1) {
        skip_ws()
        if (!scan_str()) return 0
        key = TOK_RAW
        if (key in seen) return 0
        seen[key] = 1
        skip_ws()
        if (substr(JS, JP, 1) != ":") return 0
        JP++
        if (!scan_val()) return 0
        if (key == "\"decision\"") {
            has_dec = 1; dec_type = VTYPE; dec_val = TOK_RAW
        } else if (key == "\"cancel\"") {
            has_cancel = 1; cancel_type = VTYPE; cancel_val = TOK_RAW
        } else if (key == "\"reason\"") {
            has_reason = 1; reason_type = VTYPE; reason_raw = TOK_RAW
        } else if (key == "\"errorMessage\"") {
            has_err = 1; err_type = VTYPE; err_raw = TOK_RAW
        }
        skip_ws()
        if (JP > JN) return 0
        sep = substr(JS, JP, 1)
        JP++
        if (sep == ",") continue
        if (sep == "}") break
        return 0
    }
    skip_ws()
    return JP > JN
}
NR == 1 {
    JS = $0
    sub(/^[ \t]+/, "", JS)
    sub(/[ \t\r]+$/, "", JS)
}
NR > 1 { bad = 1 }
END {
    if (bad || NR != 1 || !parse_obj() || !has_cancel || cancel_type != "bool") {
        print "INVALID"; exit 0
    }
    if (has_dec) {
        if (dec_type != "str") { print "INVALID"; exit 0 }
        if (dec_val == "\"allow\"" && cancel_val == "false") {
            print "ALLOW " JS; exit 0
        }
        if (dec_val == "\"ask\"" && cancel_val == "true" && has_reason && reason_type == "str" && str_nonempty(reason_raw)) {
            print "ASK " JS; exit 0
        }
        if (dec_val == "\"deny\"" && cancel_val == "true" && has_err && err_type == "str" && str_nonempty(err_raw)) {
            print "DENY " JS; exit 0
        }
        print "INVALID"; exit 0
    }
    if (cancel_val == "false") {
        print "ALLOW " JS; exit 0
    }
    if (cancel_val == "true" && has_err && err_type == "str" && str_nonempty(err_raw)) {
        print "DENY " JS; exit 0
    }
    print "INVALID"
}
"#;

fn script_for(runner: &str, spec: &Spec<'_>, allow_editor: bool) -> String {
    let base = if allow_editor {
        cline_script(spec)
    } else {
        cline_script_readonly(spec)
    };
    let (prefix, rest) = base
        .split_once(RUN_START)
        .expect("cline_hook missing run_commands branch");
    let (_, suffix) = rest
        .split_once(RUN_END)
        .expect("cline_hook missing read_files branch");
    let hook_flags = if allow_editor { "" } else { " --readonly" };
    let pi_run = PI_RUN_COMMANDS
        .replace("@@RUNNER@@", runner)
        .replace("@@SEGMENTS@@", SEGMENTS)
        .replace("@@HOOK_FLAGS@@", hook_flags)
        .replace("@@VERDICT_AWK@@", VERDICT_AWK);
    format!("{prefix}{pi_run}{RUN_END}{suffix}")
}

/// The `pi-hook.sh` script for an editing role.
pub(super) fn script(spec: &Spec<'_>) -> String {
    script_for("pi", spec, true)
}

/// The `pi-hook.sh` script for a read-only (`review` / `audit`) role.
pub(super) fn script_readonly(spec: &Spec<'_>) -> String {
    script_for("pi", spec, false)
}

/// The `omp-hook.sh` script for an editing role.
pub(super) fn script_omp(spec: &Spec<'_>) -> String {
    script_for("omp", spec, true)
}

/// The `omp-hook.sh` script for a read-only (`review` / `audit`) role.
pub(super) fn script_omp_readonly(spec: &Spec<'_>) -> String {
    script_for("omp", spec, false)
}
