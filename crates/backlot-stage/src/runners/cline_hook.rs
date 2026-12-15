//! The cline permission hook (S14a section 5): a POSIX `sh` script the
//! stage writes to `<cwd>/.cline/hooks/PreToolUse.sh` before
//! `terminal.run`. Cline runs it before every tool call with the
//! call's JSON on stdin; printing `{"cancel":true,"errorMessage":"…"}`
//! refuses the call and ends the agent's turn, `{"cancel":false}` lets
//! it run. It is default-deny: a call is allowed only by a rule below.
//!
//! The stage writes no `jq`: no other runner assumes it (nothing in
//! the repository shells out to it), so the hook parses the payload's
//! few fields with `sed`/`grep` and keeps every rule a literal prefix
//! or path test. Each decision appends one line to the role's signals
//! file in the shape `signals.rs` reads — the tool name and one
//! bounded target only, never file contents.

use std::path::{Path, PathBuf};

use super::claude::sh_quote;
use super::cline_hook_awk;

/// The longest command or path one signals line carries.
pub const TARGET_CAP: usize = 200;

/// What the script is generated from: the role's work area, the
/// studio's role directory and the commands the role may run.
pub struct Spec<'a> {
    /// The role's work area — the only place an edit may land outside
    /// the role's own scratch and tmp directories.
    pub worktree: &'a str,
    /// `roles/<role>/cline-signals.jsonl`; its parent is the role dir
    /// whose `scratch` and `tmp` this role may write.
    pub signals: &'a Path,
    /// The commands the role may run, bare (`backlot`, `git status`).
    pub allowed: &'a [String],
    /// The role key running under this hook (`actor-t1-c1`, `director`, ...).
    pub role: &'a str,
}

/// What the agent reads when a call is cancelled: the same words for
/// every refusal, so no path or command ever reaches its context.
pub const MESSAGE: &str = "backlot: this action is outside what the role may do, so it was \
cancelled and the turn ended. Do not retry it. If the work needs it, ask through backlot \
(backlot ask) and name the tool and the target.";

/// The mask a role's MCP file carries while the studio has no MCP
/// policy for roles: no server at all. `CLINE_MCP_SETTINGS_PATH`
/// points cline at this file, so the user's own servers never load in
/// a role's session (S14a section 6).
pub const MCP_MASK: &str = "{\"mcpServers\":{}}\n";

/// The script's bytes, ready for the hook file.
pub fn script(spec: &Spec<'_>) -> String {
    script_for(spec, true)
}

/// The script's bytes for a `readonly` role: `editor` stays omitted so
/// file writes cancel before reaching disk.
pub fn script_readonly(spec: &Spec<'_>) -> String {
    script_for(spec, false)
}

fn script_for(spec: &Spec<'_>, allow_editor: bool) -> String {
    let wt = spec.worktree.trim_end_matches('/');
    let worktree = if wt.is_empty() && !spec.worktree.is_empty() {
        "/"
    } else {
        wt
    };
    let allowed = spec.allowed.join("\n");
    let editor_tool = if allow_editor { "editor|" } else { "" };
    let editor_branch = if allow_editor {
        let private = role_private_pattern(spec.signals);
        EDITOR_BRANCH.replace("@@ROLE_PRIVATE@@", &private)
    } else {
        String::new()
    };
    SCRIPT
        .replace("@@WORKTREE@@", &sh_quote(worktree))
        .replace("@@SIGNALS@@", &sh_quote(&spec.signals.to_string_lossy()))
        .replace("@@ALLOWED@@", &sh_quote(&allowed))
        .replace("@@ROLE@@", &sh_quote(spec.role))
        .replace("@@TOKENS@@", cline_hook_awk::PAYLOAD)
        .replace("@@SEGMENTS@@", cline_hook_awk::SEGMENTS)
        .replace("@@MESSAGE@@", &sh_quote(MESSAGE))
        .replace("@@CAP@@", &TARGET_CAP.to_string())
        .replace("@@EDITOR_TOOL@@", editor_tool)
        .replace("@@EDITOR_BRANCH@@", &editor_branch)
}

const EDITOR_BRANCH: &str = r#"if [ "$name" = editor ]; then
    path=$(pick '(^|\.)input\.path$' | head -n 1)
    [ -n "$path" ] || path=$(pick '(^|\.)path$' | head -n 1)
    [ -n "$path" ] || deny "$name" tool ""
    case "$role" in
        producer|writer)
            case "$path" in
                *..*) deny "$name" path "$path" ;;
                @@ROLE_PRIVATE@@) ;;
                *) deny "$name" path "$path" ;;
            esac
            ;;
        *)
            case "$path" in
                *..*) deny "$name" path "$path" ;;
                @@ROLE_PRIVATE@@) ;;
                /*) case "$path" in "$worktree"/*) ;; *) deny "$name" path "$path" ;; esac ;;
            esac
            ;;
    esac
    ep=$path
    while [ "${ep#./}" != "$ep" ]; do
        ep=${ep#./}
    done
    case "/$ep" in
        */.git|*/.git/*|*/.cline|*/.cline/*|*/.pi|*/.pi/*|*/pi-agent|*/pi-agent/*|*/.omp|*/.omp/*|*/omp-agent|*/omp-agent/*|*/pi-guard.js|*/pi-hook.sh|*/omp-guard.js|*/omp-hook.sh|*/omp-config.yml) deny "$name" path "$path" ;;
    esac
    secret_path "$path" && deny "$name" path "$path"
    if [ -n "${BACKLOT_ROLE:-}" ]; then
        check_prot=0
        case "/$ep" in
            */artifacts|*/artifacts/*) check_prot=1 ;;
        esac
        [ -e "$path" ] && check_prot=1
        if [ "$check_prot" = 1 ]; then
            if bl=$(command -v backlot 2>/dev/null); then
                out=$(printf '%s' "$input" | "$bl" hook pi --worktree "$worktree" 2>/dev/null)
                case "$out" in
                    *'"cancel":false'*) ;;
                    *) deny "$name" path "$path" ;;
                esac
            fi
        fi
    fi
    allow "$name" path "$path"
fi

"#;

/// The role's own private write directories as `case` patterns: the
/// role dir is the signals file's parent (`roles/<role>`). Both the
/// generated spelling and its deepest canonical form match, so a
/// symlinked studio state still accepts the role's own scratch.
fn role_private_pattern(signals: &Path) -> String {
    let role_dir = signals.parent().unwrap_or(Path::new(""));
    let mut pats: Vec<String> = Vec::new();
    for dir in [role_dir.join("scratch"), role_dir.join("tmp")] {
        for path in [dir.clone(), crate::permit_cmd::deepest_canonical(&dir)] {
            let quoted = sh_quote(&path.to_string_lossy());
            let pat = format!("{quoted}/*");
            if !pats.contains(&pat) {
                pats.push(pat);
            }
        }
    }
    pats.join("|")
}

/// The hook file's path: `<cwd>/.cline/hooks/PreToolUse.sh` — where
/// cline discovers a workspace hook.
pub fn hook_path(cwd: &Path) -> PathBuf {
    cwd.join(".cline").join("hooks").join("PreToolUse.sh")
}

const SCRIPT: &str = r#"#!/bin/sh
# Written by backlot before the role's launch (S14b). Cline discovers it
# as <worktree>/.cline/hooks/PreToolUse.sh and runs it before every tool
# call: JSON on stdin, {"cancel":false} lets the call run and
# {"cancel":true,"errorMessage":"..."} refuses it and ends the turn.
# Default-deny: a call is allowed only by a rule below.
worktree=@@WORKTREE@@
signals=@@SIGNALS@@
message=@@MESSAGE@@
allowed=@@ALLOWED@@
role=@@ROLE@@
cap=@@CAP@@

json_str() {
    printf '%s' "$1" | tr -d '\000-\037' | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g'
}

# One line per decision: the verdict, the tool and one bounded target.
record() {
    ts=$(date +%s 2>/dev/null)
    case "$ts" in ''|*[!0-9]*) ts=0 ;; esac
    target=$(printf '%s' "$4" | cut -c "1-$cap")
    {
        printf '{"ts_ms":%s,"event":"PreToolUse","decision":"%s","tool_name":"%s","tool_input":{"%s":"%s"}}\n' \
            "$((ts * 1000))" "$1" "$(json_str "$2")" "$3" "$(json_str "$target")" >>"$signals"
    } 2>/dev/null
}

allow() { record allow "$1" "$2" "$3"; printf '{"cancel":false}\n'; exit 0; }
deny() {
    record cancel "$1" "$2" "$3"
    printf '{"cancel":true,"errorMessage":"%s"}\n' "$message"
    exit 0
}

# Whether an unruled segment invokes a remote transport (through wrappers)
# and should defer to `backlot hook --runner cline`.
is_remote_seg() {
    words=$(printf '%s' "$1" | tr '\t' ' ' | tr -d '"' | tr -d "'")
    old_ifs=$IFS
    IFS=' '
    set -- $words
    IFS=$old_ifs
    while [ "$#" -gt 0 ]; do
        w=$1
        case "$w" in
            *=*) shift; continue ;;
        esac
        base=${w##*/}
        case "$base" in
            env)
                shift
                while [ "$#" -gt 0 ]; do
                    case "$1" in
                        --) shift; break ;;
                        *=*) shift ;;
                        -u|--unset|-C|--chdir|-S|--split-string|--argv0)
                            shift
                            [ "$#" -gt 0 ] && shift
                            ;;
                        -*) shift ;;
                        *) break ;;
                    esac
                done
                ;;
            sshpass)
                shift
                while [ "$#" -gt 0 ]; do
                    case "$1" in
                        --) shift; break ;;
                        -p|-f|-d|-P)
                            shift
                            [ "$#" -gt 0 ] && shift
                            ;;
                        -*) shift ;;
                        *) break ;;
                    esac
                done
                ;;
            timeout)
                shift
                while [ "$#" -gt 0 ]; do
                    case "$1" in
                        --) shift; break ;;
                        -k|--kill-after|-s|--signal)
                            shift
                            [ "$#" -gt 0 ] && shift
                            ;;
                        -*) shift ;;
                        *) break ;;
                    esac
                done
                [ "$#" -gt 0 ] && shift
                ;;
            nice)
                shift
                while [ "$#" -gt 0 ]; do
                    case "$1" in
                        --) shift; break ;;
                        -n|--adjustment)
                            shift
                            [ "$#" -gt 0 ] && shift
                            ;;
                        -*) shift ;;
                        *) break ;;
                    esac
                done
                ;;
            command)
                shift
                while [ "$#" -gt 0 ]; do
                    case "$1" in
                        --) shift; break ;;
                        -*v*|*-V*) return 1 ;;
                        -*) shift ;;
                        *) break ;;
                    esac
                done
                ;;
            nohup|exec|time)
                shift
                while [ "$#" -gt 0 ]; do
                    case "$1" in
                        --) shift; break ;;
                        -p) shift ;;
                        *) break ;;
                    esac
                done
                ;;
            ssh|scp|rsync) return 0 ;;
            *) return 1 ;;
        esac
    done
    return 1
}

# Whether the bare command is one the role may run.
rule_allowed() {
    while IFS= read -r rule; do
        [ -n "$rule" ] || continue
        case "$1" in
            "$rule") return 0 ;;
            "$rule "*) return 0 ;;
        esac
    done <<RULES
$allowed
RULES
    return 1
}

# A path holding account material, a key, the stage's own files or a
# process environment (a proxy URL can carry credentials).
secret_path() {
    p=$1
    while [ "${p#./}" != "$p" ]; do
        p=${p#./}
    done
    case "/$p" in
        */.ssh|*/.ssh/*|*/.aws|*/.aws/*|*/.gnupg|*/.gnupg/*) return 0 ;;
        */.netrc|*/_netrc|*/.git-credentials|*/.npmrc|*/.pypirc) return 0 ;;
        */id_rsa*|*/id_ed25519*|*/id_ecdsa*|*/.credentials*|*/credentials*) return 0 ;;
        */.env|*/.env.*|*/.config/gh/*|*/.config/backlot/*) return 0 ;;
        */.cline|*/.cline/*|*/.git/config) return 0 ;;
        */.pi|*/.pi/*|*/pi-agent|*/pi-agent/*|*/pi-guard.js|*/pi-hook.sh) return 0 ;;
        */.omp|*/.omp/*|*/omp-agent|*/omp-agent/*|*/omp-guard.js|*/omp-hook.sh|*/omp-config.yml) return 0 ;;
        */proc/*/environ|*/proc/self/environ|*/proc/thread-self/environ) return 0 ;;
        */.codex/auth.json|*/.claude/*) return 0 ;;
        */.config/cursor/*|*/.cursor/*|*/.config/devin/*|*/.commandcode/*) return 0 ;;
        */.config/secrets/*|*/.docker/config.json|*/.kube/config) return 0 ;;
        */.zshrc|*/.bashrc|*/.profile|*/.zshenv|*/.bash_profile) return 0 ;;
    esac
    return 1
}

# A command's arguments may name a secret too: `git diff --no-index
# /proc/self/environ /dev/null` prints the environment, and a commit's
# `-F` would echo it. Every word is checked with its quotes removed, and
# the value of an `--opt=value` as well. The `..` ban is not applied
# here: `main..HEAD` is an ordinary git range.
secret_arg() {
    secret_path "$1" && return 0
    case "$1" in
        -*=*) secret_path "${1#*=}" && return 0 ;;
    esac
    case "${1##*/}" in
        .env|.env.*|.netrc|_netrc|.git-credentials|.npmrc|.pypirc) return 0 ;;
        id_rsa|id_ed25519|id_ecdsa|.credentials.json|pi-guard.js|pi-hook.sh|omp-guard.js|omp-hook.sh|omp-config.yml) return 0 ;;
    esac
    return 1
}

# Whether any word of an allowed segment names a secret.
args_leak() {
    words=$(printf '%s' "$1" | tr -d '"' | tr -d "'")
    old_ifs=$IFS
    IFS=' '
    for word in $words; do
        secret_arg "$word" && { IFS=$old_ifs; return 0; }
    done
    IFS=$old_ifs
    return 1
}

# Hole 3: refuse BACKLOT_*, interpreter code that writes the queue or
# reaches the core socket, detach tricks, env/printenv/environment-dump
# builtins, card apply|cancel, permit revoke, server control, studio
# member add and unauthorised backlot approve.
hole3_blocked() {
    h3=$1
    case "$1" in
        *BACKLOT_*) return 0 ;;
        *systemd-run*|*"tmux new -d"*|*"tmux new-session -d"*) return 0 ;;
    esac
    words=$(printf '%s' "$1" | tr '\t' ' ' | tr -d '"' | tr -d "'")
    old_ifs=$IFS
    IFS=' '
    set -- $words
    IFS=$old_ifs
    prog=
    saw_end_opts=0
    prog_argc=0
    has_non_opt=0
    has_p=0
    has_x=0
    has_ev=0
    compgen_act=0
    for w in "$@"; do
        case "$w" in
            --ignore-environment) return 0 ;;
        esac
        if [ -z "$prog" ]; then
            case "$w" in
                *=*) continue ;;
            esac
            base=${w##*/}
            case "$base" in
                env|printenv) return 0 ;;
                builtin) continue ;;
            esac
            prog=$base
            continue
        fi
        prog_argc=$((prog_argc + 1))
        if [ "$compgen_act" = 1 ]; then
            compgen_act=0
            case "$w" in
                export|variable) has_ev=1 ;;
            esac
            continue
        fi
        if [ "$saw_end_opts" = 0 ]; then
            case "$w" in
                --) saw_end_opts=1; continue ;;
                --*) has_non_opt=1 ;;
                -*)
                    case "$w" in *p*) has_p=1 ;; esac
                    case "$w" in *x*) has_x=1 ;; esac
                    if [ "$prog" = compgen ]; then
                        case "$w" in
                            -*A*)
                                before_a=${w%%A*}
                                after_a=${w#*A}
                                case "$before_a" in *e*|*v*) has_ev=1 ;; esac
                                case "$after_a" in
                                    '') compgen_act=1 ;;
                                    export|variable) has_ev=1 ;;
                                esac
                                ;;
                            *e*|*v*) has_ev=1 ;;
                        esac
                    else
                        case "$w" in *e*|*v*) has_ev=1 ;; esac
                    fi
                    ;;
                +*)
                    if [ "$prog" = declare ] || [ "$prog" = typeset ]; then
                        case "$w" in *p*) has_p=1 ;; esac
                        case "$w" in *x*) has_x=1 ;; esac
                    else
                        has_non_opt=1
                    fi
                    ;;
                *) has_non_opt=1 ;;
            esac
        else
            has_non_opt=1
        fi
    done
    case "$prog" in
        export)
            [ "$has_non_opt" = 0 ] && return 0
            [ "$has_p" = 1 ] && return 0
            ;;
        declare|typeset)
            [ "$has_non_opt" = 0 ] && return 0
            [ "$has_p" = 1 ] && return 0
            [ "$has_x" = 1 ] && return 0
            ;;
        set)
            [ "$prog_argc" -eq 0 ] && return 0
            ;;
        compgen)
            [ "$has_ev" = 1 ] && return 0
            ;;
    esac
    # Only interpreter code names the queue or the socket: `grep doc.set`
    # and `cargo test -p herdr-core` are ordinary studio work.
    case "$prog" in
        python|python3|node|perl|ruby|deno|bun|php|lua)
            case "$h3" in
                *plugin.backlot.req*|*doc.set*) return 0 ;;
            esac
            case "$h3" in
                *herdr-core*)
                    case "$h3" in
                        *.sock*|*/run/user/*|*XDG_RUNTIME_DIR*) return 0 ;;
                    esac
                    ;;
            esac
            case "$h3" in
                *HC_SOCKET*|*HC_TERMINAL_SOCKET*)
                    case "$h3" in
                        *os.environ*|*process.env*|*getenv*|*'$HC_'*|*'ENV['*) return 0 ;;
                    esac
                    ;;
            esac
            ;;
    esac
    [ "$prog" = backlot ] || return 1
    sub1=
    sub2=
    saw_as=0
    person=
    expect=
    in_bl=0
    for w in "$@"; do
        if [ "$in_bl" = 0 ]; then
            [ "${w##*/}" = backlot ] && in_bl=1
            continue
        fi
        if [ -n "$expect" ]; then
            [ "$expect" = person ] && person=$w
            expect=
            continue
        fi
        case "$w" in
            --as) saw_as=1; expect=val ;;
            --as=*) saw_as=1 ;;
            --person) expect=person ;;
            --person=*) person=${w#*=} ;;
            --studio|--task|--session|--remote|--server|--via|--decision|--reason) expect=val ;;
            -*) ;;
            *)
                if [ -z "$sub1" ]; then
                    sub1=$w
                elif [ -z "$sub2" ]; then
                    sub2=$w
                fi
                ;;
        esac
    done
    case "$sub1:$sub2" in
        card:apply|card:cancel|perms:revoke|permit:revoke) return 0 ;;
        server:run|server:start|server:stop|server:adopt|server:service) return 0 ;;
        machine:install|studio:member|hollywood:switch|hollywood:setup|design:sign) return 0 ;;
        approve:*)
            case "$role" in
                producer|director) ;;
                *) return 0 ;;
            esac
            [ "$saw_as" = 0 ] || return 0
            [ "$person" != "$role" ] || return 0
            ;;
    esac
    return 1
}

input=$(cat 2>/dev/null)

# The payload's strings, decoded: one `path<TAB>value` line each, where
# the path says where in the call the string sat (`tool_call.input.
# commands[0]`). A `"` closes a string only when it is not escaped, so
# an escaped quote cannot end a record early; `\n` and `\r` decode to a
# command separator, `\t` to a space; `\b`, `\f` and `\uXXXX` — which
# only control characters need — refuse the whole call.
tokens=$(printf '%s' "$input" | awk '
@@TOKENS@@
')

# Every decoded value whose path matches the pattern, one per line.
pick() {
    printf '%s\n' "$tokens" | awk -F '\t' -v re="$1" '$1 ~ re { print $2 }'
}

name=$(pick '(^|\.)tool_call\.name$' | head -n 1)
[ -n "$name" ] || name=$(pick '(^|\.)name$' | head -n 1)

case "$tokens" in
    *@@REFUSE@@*) deny "$name" tool "" ;;
esac

# The network tools and every MCP name are always refused; the four
# file and shell tools are checked against the rules.
case "$name" in
    web_search|fetch_web_content|composio_*) deny "$name" tool "" ;;
    *__*) deny "$name" tool "" ;;
    run_commands|read_files|@@EDITOR_TOOL@@search_codebase) ;;
    *) deny "$name" tool "" ;;
esac

if [ "$name" = search_codebase ]; then
    # The input's shape is unmeasured, so every decoded string that
    # looks like a path — absolute, home-relative or holding a `/` —
    # goes through the same `..` and secret checks as a read.
    bad=
    old=$IFS
    set -f
    IFS='
'
    for v in $(printf '%s\n' "$tokens" | cut -f2-); do
        case "$v" in
            '') continue ;;
            /*|~*|*/*)
                case "$v" in *..*) bad=$v; continue ;; esac
                secret_path "$v" && bad=$v
                ;;
        esac
    done
    set +f
    IFS=$old
    [ -z "$bad" ] || deny "$name" path "$bad"
    allow "$name" tool ""
fi

if [ "$name" = run_commands ]; then
    list=$(pick '(^|\.)commands\[[0-9]+\]$')
    [ -n "$list" ] || deny "$name" tool ""
    bad=
    need_remote=0
    old=$IFS
    # No globbing: a `*` in a command must reach the rule test as a
    # character, not expand against the worktree.
    set -f
    IFS='
'
    for one in $list; do
        segs=$(printf '%s' "$one" | awk '
@@SEGMENTS@@
')
        case "$segs" in
            *@@REFUSE@@*) bad=$one; continue ;;
        esac
        for seg in $segs; do
            seg=$(printf '%s' "$seg" | sed -e 's/^[[:space:]]*//' -e 's/[[:space:]]*$//')
            [ -n "$seg" ] || continue
            hole3_blocked "$seg" && { bad=$seg; continue; }
            args_leak "$seg" && { bad=$seg; continue; }
            if rule_allowed "$seg"; then
                continue
            fi
            if is_remote_seg "$seg"; then
                need_remote=1
                continue
            fi
            bad=$seg
        done
    done
    set +f
    IFS=$old
    [ -z "$bad" ] || deny "$name" command "$bad"
    first=$(printf '%s' "$list" | tr '\037' '\n' | head -n 1)
    if [ "$need_remote" = 1 ]; then
        if bl=$(command -v backlot 2>/dev/null); then
            out=$(printf '%s' "$input" | "$bl" hook --runner cline 2>/dev/null)
            case "$out" in
                *'"cancel":false'*) allow "$name" command "$first" ;;
                *'"cancel":true'*)
                    err=$(printf '%s' "$out" | sed -n 's/.*"errorMessage":"\([^"]*\)".*/\1/p')
                    [ -n "$err" ] || err=$message
                    record cancel "$name" command "$first"
                    printf '{"cancel":true,"errorMessage":"%s"}\n' "$(json_str "$err")"
                    exit 0
                    ;;
                *) deny "$name" command "$first" ;;
            esac
        fi
        deny "$name" command "$first"
    fi
    allow "$name" command "$first"
fi

if [ "$name" = read_files ]; then
    paths=$(pick '(^|\.)files\[[0-9]+\]\.path$')
    [ -n "$paths" ] || paths=$(pick '(^|\.)path$')
    [ -n "$paths" ] || deny "$name" tool ""
    bad=
    old=$IFS
    set -f
    IFS='
'
    for path in $paths; do
        case "$path" in ''|*..*) bad=$path; continue ;; esac
        secret_path "$path" && bad=$path
    done
    set +f
    IFS=$old
    [ -z "$bad" ] || deny "$name" path "$bad"
    first=$(printf '%s' "$paths" | head -n 1)
    allow "$name" path "$first"
fi

@@EDITOR_BRANCH@@deny "$name" tool ""
"#;
