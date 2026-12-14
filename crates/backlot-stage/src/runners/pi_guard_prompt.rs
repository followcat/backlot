//! JS interactive confirmation helpers embedded into `pi-guard.js`.

pub(super) const PROMPT_HELPERS: &str = r#"const NO_UI_ASK_REASON =
  "backlot: bash command requires interactive permission prompt (no UI available)";
const PROMPT_DENIED_REASON = "Command denied by permission prompt";
const PROMPT_CONTROL_CHARS = /[\u0000-\u001f\u007f-\u009f\u2028\u2029]/g;
const BASH_DISALLOWED_CONTROLS = /[\u0000-\u0008\u000b-\u001f\u007f-\u009f\u2028\u2029]/;

function formatPromptCommand(command) {
  return String(command ?? "")
    .replace(/\r\n/g, "\n")
    .replace(/\n/g, " ⏎ ")
    .replace(/\t/g, " ")
    .replace(PROMPT_CONTROL_CHARS, " ")
    .trim();
}

function handleBashToolCall(input, cwd, ctx) {
  if (
    !input ||
    typeof input.command !== "string" ||
    input.command.length === 0 ||
    BASH_DISALLOWED_CONTROLS.test(input.command) ||
    !path.isAbsolute(cwd)
  ) {
    return deny();
  }
  const res = runHook({
    cwd,
    tool_call: { name: "run_commands", input: { commands: [input.command] } },
  });
  if (res.verdict === "allow") return undefined;
  if (res.verdict !== "ask") return deny(res.reason);
  if (!ctx || !ctx.hasUI || !ctx.ui || typeof ctx.ui.confirm !== "function") {
    return deny(NO_UI_ASK_REASON);
  }
  const title = "backlot permission: " + formatPromptCommand(input.command);
  const message = "Run this shell command?";
  const opts = ctx.signal !== undefined ? { signal: ctx.signal } : undefined;
  try {
    const p = opts
      ? ctx.ui.confirm(title, message, opts)
      : ctx.ui.confirm(title, message);
    return Promise.resolve(p).then(
      (ok) => (ok === true ? undefined : deny(PROMPT_DENIED_REASON)),
      () => deny(PROMPT_DENIED_REASON)
    );
  } catch {
    return deny(PROMPT_DENIED_REASON);
  }
}"#;
