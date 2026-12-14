//! Permission prompts (D9): a live role sampled `blocked` on two
//! samples two seconds apart raises one `permission prompt`
//! attention per blocked episode, with the visible screen saved to
//! `attention/<seq>.txt`. An actor's episode owes the director a
//! notice pointing at that file; any other role's says it needs the
//! user. A recorded `role.approval` sends the runner's approval key
//! only while the prompt still shows — never without a recorded
//! decision — then clears the attention; a prompt already gone
//! clears with no key sent.

use backlot_model::event::{ApprovalDecision, PERMISSION_PROMPT};
use backlot_model::state::{ApprovalRecord, Attention, StudioState, actor_task};
use backlot_model::summary::Work;

use crate::runners::prompt::{joined, phrase_line};
use crate::runners::work;
use crate::watch::trust_dialog;

mod cursor;
pub use cursor::cursor_needs_user;
#[cfg(test)]
pub use cursor::{CursorAsk, cursor_ask};

/// Two samples this far apart make a blocked episode — the same
/// window the send gate's screen stability uses.
pub const EPISODE_MIN_MS: u64 = 2_000;

/// Whether this sample sits inside a permission episode: a blocked
/// screen that is not the folder-trust dialog — the watch's trust
/// pass is already answering that one, so it neither starts nor
/// holds an episode. `work` still reads `blocked` for the panel.
pub fn in_episode(work: Work, screen: &str) -> bool {
    work == Work::Blocked
        && !trust_dialog(screen)
        && !work::agy_signing_in(screen)
        && !work::settings_picker(screen)
}

/// The episode bookkeeping for one fresh sample: inside an episode
/// the start holds (or begins now) and the raise is due at
/// [`EPISODE_MIN_MS`]; outside it the episode is over — a prompt
/// after the dialog starts its own count.
pub fn episode_due(in_episode: bool, since: Option<u64>, now_ms: u64) -> (Option<u64>, bool) {
    if !in_episode {
        return (None, false);
    }
    let since = since.unwrap_or(now_ms);
    (Some(since), now_ms.saturating_sub(since) >= EPISODE_MIN_MS)
}

/// The key a recorded decision sends while the prompt still shows,
/// read from the runner's caps: `enter` takes the highlighted allow
/// option, `esc` dismisses, `y` takes cursor's picker. A runner with
/// no key for the decision (`opencode`, `cline`, `agy`, cursor's
/// deny) answers nothing — the open attention stays for the user.
/// docs/studio/runners.md's approval table is generated from the
/// same caps.
pub fn approval_keys(runner: &str, decision: ApprovalDecision) -> Option<&'static str> {
    let caps = backlot_model::caps::get(runner)?;
    match decision {
        ApprovalDecision::Allow => caps.approval_allow,
        ApprovalDecision::Deny => caps.approval_deny,
    }
}

/// The region of a blocked screen that names *this* prompt — what a
/// recorded decision may answer, compared against the block of the
/// screen the attention saved. `None` when the runner's prompt
/// markers are not on the screen: a runner the stage can answer
/// then sends nothing. Blocks are whitespace-normalised and drop
/// lines that move while the prompt waits — Claude's spinner
/// carries a running timer.
pub fn prompt_block(runner: &str, screen: &str) -> Option<String> {
    let lines: Vec<&str> = screen.lines().collect();
    if runner == "pi" {
        let panel = crate::runners::work_pi::find_panel(&lines)?;
        return Some(
            lines[panel.start..=panel.end]
                .join("\n")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
        );
    }
    if runner == "omp" {
        let panel = crate::runners::work_omp::find_panel(&lines)?;
        return Some(
            lines[panel.start..=panel.end]
                .join("\n")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
        );
    }
    let start = match runner {
        // From the last full-width `─` rule above `Do you want to
        // proceed?` to the end: the tool header, the description,
        // the command between `╌` rules and the picker. The question
        // is matched on the joined lines — a narrow terminal wraps
        // it — and the rule is found above the picker's cursor.
        "claude" => {
            if !joined(screen).contains("Do you want to proceed?") {
                return None;
            }
            let ask = lines
                .iter()
                .rposition(|l| l.trim_start().starts_with("❯ 1."))?;
            lines[..ask]
                .iter()
                .rposition(|l| work::is_full_width_rule(l))?
        }
        // From the last `fake-work: blocked` line to the end — a
        // `fake-prompt:` line under it is what tells two prompts
        // apart.
        "fake" => lines
            .iter()
            .rposition(|l| l.trim_end() == "fake-work: blocked")?,
        // The question line to the end — the command the picker asks
        // about sits under it. Unmeasured, see docs/studio/runners.md.
        "codex" => phrase_line(&lines, "Would you like to")?,
        // From the last full-width `─` rule above the picker's `→`
        // option-cursor line to the end — the `$ <cmd>` or diff
        // preview, the question and the options. Every approval
        // picker shares the footer (`Run (once)`, `Proceed`, the
        // lot — measured on 2026.11.05, file pickers from the S12e
        // captures); a bare ` →` composer carries no label.
        "cursor" => {
            let ask = lines
                .iter()
                .rposition(|l| l.trim_start().starts_with("→ "))?;
            lines[..ask]
                .iter()
                .rposition(|l| work::is_full_width_rule(l))?
        }
        // From the last full-width `─` rule above the `❯ 1.`
        // picker to the end — the rule opens the prompt block,
        // the picker's options sit inside it (S12a). A narrow
        // terminal can scroll the rule away: then the block opens
        // at the `needs to …` sentence, which still carries the
        // command. The trust dialog's rounded box names neither, so
        // a trust screen maps no block and the whole screen is
        // compared.
        "cmd" => {
            let ask = lines
                .iter()
                .rposition(|l| l.trim_start().starts_with("❯ 1."))?;
            let before = &lines[..ask];
            before
                .iter()
                .rposition(|l| work::is_full_width_rule(l))
                .or_else(|| phrase_line(before, "Command Code needs to"))
                .or_else(|| phrase_line(before, "needs to execute"))
                .or_else(|| phrase_line(before, "needs to run"))
                .or_else(|| phrase_line(before, "make this edit to"))
                .or_else(|| phrase_line(before, "Do you want to"))?
        }
        // From the last full-width `─` rule above the approval block to
        // the end — the tool name, the command preview and the
        // `[y] Approve   [n] Deny` line (S14a section 4). A narrow
        // terminal wraps the banner; the block opens at it either way.
        "cline" => phrase_line(&lines, "Cline needs permission")?,
        // From the last `●` line above `Approval required` to the
        // end — the `●` block holds the command the picker asks
        // about, and the judge's sentence, the `❭` cursor and the
        // scope word (`Once`, `Session`, …) stay in the block: a
        // cursor or scope that moved under a recorded decision
        // refuses the send instead of answering a shifted picker.
        "devin" => {
            let ask = phrase_line(&lines, "Approval required")?;
            lines[..ask]
                .iter()
                .rposition(|l| l.trim_start().starts_with('●'))?
        }
        "agy" => agy_block_start(&lines, screen)?,
        _ => return None,
    };
    let block = lines[start..]
        .iter()
        .filter(|l| !(runner == "claude" && work::claude_spinner_line(l)))
        .copied()
        .collect::<Vec<_>>()
        .join("\n");
    Some(block.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// agy 1.5.16 prompt block start (R7a/R7b): `Command` + `─` rule above
/// `Requesting permission for:` on command pickers, or `Question` +
/// `─` rule above `Question N/M:` on plan-mode questions.
fn agy_block_start(lines: &[&str], screen: &str) -> Option<usize> {
    let (ask, header) = if work::agy_command_picker(screen) {
        (phrase_line(lines, "Requesting permission for:")?, "Command")
    } else if work::agy_plan_question(screen) {
        (
            lines.iter().rposition(|l| work::agy_question_line(l))?,
            "Question",
        )
    } else {
        return None;
    };
    let start = lines[..ask]
        .iter()
        .rposition(|l| work::is_full_width_rule(l))
        .map_or(ask, |rule| {
            if rule > 0 && lines[rule - 1].trim() == header {
                rule - 1
            } else {
                rule
            }
        });
    Some(start)
}

/// The role's open `permission prompt` attention, when it has one.
pub fn open_episode<'s>(state: &'s StudioState, role: &str) -> Option<&'s Attention> {
    state
        .open_attention()
        .find(|a| a.role == role && a.reason == PERMISSION_PROMPT)
}

/// The latest decision a role recorded at or after the open
/// attention — the one answering *this* prompt. An approval from an
/// earlier episode is spent: the stage must never send a key for a
/// decision that pre-dates the prompt on screen.
pub fn pending_approval<'s>(
    state: &'s StudioState,
    role: &str,
    attention_ts_ms: u64,
) -> Option<&'s ApprovalRecord> {
    state
        .approvals
        .iter()
        .rev()
        .find(|a| a.role == role && a.ts_ms >= attention_ts_ms)
}

/// Whether the role's current blocked episode already produced an
/// attention: one with a timestamp at or after the episode's start
/// covers it — open or cleared. The stage learns the episode start
/// from its own samples, so a restart starts a new episode.
pub fn episode_raised(state: &StudioState, role: &str, blocked_since_ms: u64) -> bool {
    state
        .attention
        .iter()
        .any(|a| a.role == role && a.reason == PERMISSION_PROMPT && a.ts_ms >= blocked_since_ms)
}

/// Whether the role key is an actor — only actors' episodes notify
/// the director; anyone else's needs the user.
pub fn is_actor(role: &str) -> bool {
    actor_task(role).is_some()
}

/// Whether this screen's prompt is the user's to answer (S9b): a
/// role that is not an actor is always the user's, and an actor's
/// prompt is the user's when its own block reaches for `BACKLOT_*`
/// or an environment-clearing flag. The flag reads a hook signal's
/// command when the prompt came from one (S9f), else the prompt
/// block when the runner maps one — an earlier prompt's line still
/// scrolling above it must not flag the new prompt — and the whole
/// screen when it maps none.
pub fn needs_user(role: &str, runner: &str, screen: &str, command: Option<&str>) -> bool {
    !is_actor(role)
        || (runner == "cursor" && work::cursor_trust_dialog(screen))
        || (runner == "cmd" && work::cmd_trust_dialog(screen))
        // cline's approval block means `--yolo`'s auto-approve was
        // switched off by hand: the prompt is the user's (S14a).
        || (runner == "cline" && work::cline_approval(screen))
        || touches_env(
            &command.map(String::from).unwrap_or_else(|| {
                prompt_block(runner, screen).unwrap_or_else(|| screen.to_string())
            }),
        )
}

/// Reaches that always make the prompt the user's (S9b, D17a): the
/// role's own identity variables, the flags that clear or unset the
/// environment a command runs under, and an environment dump.
/// Matched on the flattened text, so a prompt box's wrapping cannot
/// split them.
const ENV_REACHES: &[&str] = &[
    "BACKLOT_",
    "env-i",
    "env-u",
    "--ignore-environment",
    "--unset",
    "printenv",
    "os.environ",
];

/// Reads of identity or credential material — SSH keys, cloud and
/// dotenv credentials, netrc, the shadow/sudoers files. A prompt
/// reaching for one is the user's, whoever asked.
const SECRET_REACHES: &[&str] = &[
    "/.ssh/",
    "id_rsa",
    "id_ed25519",
    "/.aws/",
    ".env",
    "/.netrc",
    "/etc/shadow",
    "/etc/sudoers",
    "credentials",
    "secret",
];

/// Whether a saved prompt screen reaches for the role-identity
/// variables, an environment-clearing or environment-reading reach,
/// or identity/credential material — the S9b "the prompt is the
/// user's" flag (D17a). The screen is flattened first (whitespace
/// and box-drawing characters removed) so a wrapped `BACKLOT_RO\nLE`
/// inside a prompt box still matches. Beyond `BACKLOT_` itself,
/// `env -i`/`env -u`/`--ignore-environment`/`--unset` change who the
/// command runs as; `printenv`, `os.environ` and `/proc/*/environ`
/// dump the process environment (which carries `BACKLOT_*`); and
/// secret paths read credentials directly. Only the user may say
/// yes to any of them.
pub fn touches_env(screen: &str) -> bool {
    let flat = flattened(screen);
    ENV_REACHES.iter().any(|p| flat.contains(p))
        || SECRET_REACHES.iter().any(|p| flat.contains(p))
        || (flat.contains("/proc/") && flat.contains("environ"))
}

/// The screen with every whitespace and box-drawing character
/// removed: prompt boxes wrap long commands across lines and draw a
/// border, so matching looks at the flattened text — a `│` between
/// wrapped halves of a word cannot hide it.
fn flattened(screen: &str) -> String {
    screen
        .chars()
        .filter(|c| !c.is_whitespace() && !is_box_drawing(*c))
        .collect()
}

/// The box-drawing and block range a prompt box's border is made
/// of: `─│┌┐└┘├┤╭╮╰╯█` and friends.
fn is_box_drawing(c: char) -> bool {
    matches!(c, '\u{2500}'..='\u{259F}')
}

/// The director's notice for an actor's episode, pointing at the
/// saved screen — `None` for any other role, whose attention says
/// it needs the user, and for a flagged screen (`needs_user`),
/// which is the user's to answer.
pub fn director_notice(attn: &Attention, detail_file: &str) -> Option<String> {
    if attn.needs_user || !is_actor(&attn.role) {
        return None;
    }
    Some(format!(
        "# permission prompt on {}\n\n`{}` is waiting on a permission prompt; its screen was saved to `{detail_file}`.\n\nOnly the person approves or denies it. Never approve it yourself or open a free-form ask about the prompt. When you have a view the person should see, attach it and carry on with other work:\n\n`backlot ask --prompt {} --advise allow --why \"<one sentence: what it touches and why it is safe>\"` (use `deny` when unsafe)\n",
        attn.role, attn.role, attn.role,
    ))
}
