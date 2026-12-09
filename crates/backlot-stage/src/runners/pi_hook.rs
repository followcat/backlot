//! The pi runner permission hook (`AD-10` / `t17`): builds `pi-hook.sh` by
//! keeping `cline_hook`'s path/payload/rule framework while replacing the
//! `run_commands` classifier branch so unruled shell commands delegate to
//! `backlot hook pi`.

use backlot_model::event::CheckDecl;

use super::cline_hook::{Spec, script as cline_script, script_readonly as cline_script_readonly};
use super::cline_hook_awk::SEGMENTS;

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
            if rule_allowed "$seg"; then :; else need_backlot=1; fi
        done
    done
    set +f
    IFS=$old
    [ -z "$bad" ] || deny "$name" command "$bad"
    [ -n "$saw" ] || deny "$name" tool ""
    first=$(printf '%s' "$list" | tr '\037' '\n' | head -n 1)
    if [ -n "$need_backlot" ]; then
        if bl=$(command -v backlot 2>/dev/null); then
            out=$(printf '%s' "$input" | "$bl" hook pi --worktree "$worktree" --file "$signals" 2>/dev/null)
            rc=$?
            trimmed=$(printf '%s' "$out" | tr -d '\r\n' | sed -e 's/^[[:space:]]*//' -e 's/[[:space:]]*$//')
            if [ "$rc" -eq 0 ] && [ "$trimmed" = '{"cancel":false}' ]; then
                allow "$name" command "$first"
            fi
            err=$(printf '%s' "$trimmed" | sed -n 's/^.*"errorMessage"[[:space:]]*:[[:space:]]*"\(.*\)"}$/\1/p')
            if [ -n "$err" ]; then
                record cancel "$name" command "$first"
                printf '{"cancel":true,"errorMessage":"%s"}\n' "$(json_str "$err")"
                exit 0
            fi
        fi
        deny "$name" command "$first"
    fi
    allow "$name" command "$first"
fi

"#;

/// Allowed shell rule prefixes for `pi-hook.sh`: omits `native_read_only()`
/// because read-only shell commands are classified by `backlot hook pi`.
pub(super) fn allow_commands_for(role: &str, checks: &[CheckDecl], readonly: bool) -> Vec<String> {
    if role == "hollywood" {
        return super::claude::hollywood_commands()
            .iter()
            .map(|c| (*c).to_string())
            .collect();
    }
    let mut cmds = vec!["backlot".to_string()];
    let is_actor = crate::permit::is_actor(role);
    if is_actor && !readonly {
        cmds.push("git add".to_string());
        cmds.push("git commit".to_string());
    }
    if role == "director" {
        cmds.push("git merge".to_string());
    }
    if (is_actor && !readonly) || role == "director" {
        for c in checks {
            if !c.run.trim().is_empty() && !c.run.contains(['\'', '\n']) {
                cmds.push(c.run.clone());
            }
        }
    }
    cmds
}

fn script_for(spec: &Spec<'_>, allow_editor: bool) -> String {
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
    let pi_run = PI_RUN_COMMANDS.replace("@@SEGMENTS@@", SEGMENTS);
    format!("{prefix}{pi_run}{RUN_END}{suffix}")
}

/// The `pi-hook.sh` script for an editing role.
pub(super) fn script(spec: &Spec<'_>) -> String {
    script_for(spec, true)
}

/// The `pi-hook.sh` script for a read-only (`review` / `audit`) role.
pub(super) fn script_readonly(spec: &Spec<'_>) -> String {
    script_for(spec, false)
}
