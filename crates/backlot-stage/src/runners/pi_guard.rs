//! Fail-closed pi extension guard generator (AD-1..AD-8).
//!
//! Renders `<role_dir>/pi-guard.js`, loaded via `pi -e <role_dir>/pi-guard.js`.
//! Every tool call is validated synchronously against `<role_dir>/pi-hook.sh`
//! (`cline_hook`) before execution.

use std::path::{Path, PathBuf};

#[path = "pi_guard_prompt.rs"]
mod prompt;

/// Render the fail-closed ESM `pi-guard.js` extension bound to `hook_path`,
/// `worktree` and the role's read roots (the worktree is always one).
pub(crate) fn guard_script(hook_path: &Path, worktree: &Path, read_roots: &[PathBuf]) -> String {
    let hook_lit =
        serde_json::to_string(&hook_path.to_string_lossy().as_ref()).expect("hook path json");
    let worktree_lit =
        serde_json::to_string(&worktree.to_string_lossy().as_ref()).expect("worktree path json");
    let roots: Vec<String> = read_roots
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let roots_lit = serde_json::to_string(&roots).expect("read roots json");
    let body = TEMPLATE
        .replace("@@FILTER_HELPERS@@", super::pi_guard_filter::FILTER_HELPERS)
        .replace("@@PROMPT_HELPERS@@", prompt::PROMPT_HELPERS)
        .replace("@@TOOL_RESULT@@", super::pi_guard_filter::TOOL_RESULT_HOOK);
    format!(
        "import fs from \"node:fs\";\n\
         import os from \"node:os\";\n\
         import path from \"node:path\";\n\
         import {{ spawnSync }} from \"node:child_process\";\n\
         import {{ fileURLToPath }} from \"node:url\";\n\n\
         const HOOK_PATH = {hook_lit};\n\
         const WORKTREE_RAW = {worktree_lit};\n\
         const READ_ROOTS_RAW = {roots_lit};\n\
         {body}"
    )
}

const TEMPLATE: &str = r#"const BLOCK_FALLBACK = "backlot: blocked by pi-guard (fail-closed)";
const UNICODE_SPACES = /[\u00A0\u2000-\u200A\u202F\u205F\u3000]/g;
const CONTROL_CHARS = /[\u0000-\u001f\u007f-\u009f]/g;

function trimTrailingSlash(p) {
  if (typeof p !== "string" || p.length === 0) return "";
  if (p === "/") return "/";
  return p.replace(/\/+$/, "") || "/";
}

function sanitizeStatusMessage(raw) {
  const cleaned =
    String(raw ?? "")
      .replace(CONTROL_CHARS, " ")
      .trim() || "error";
  const chars = Array.from(cleaned);
  let end = Math.min(chars.length, 200);
  let out = chars.slice(0, end).join("");
  while (Buffer.byteLength(out, "utf8") > 2048 && end > 0) {
    end -= 1;
    out = chars.slice(0, end).join("");
  }
  return out || "error";
}

function resolveRealWithSymlinks(absPath) {
  let parts = absPath.split("/").filter(Boolean);
  let acc = "/";
  let i = 0;
  let hops = 0;
  while (i < parts.length) {
    const next = acc === "/" ? "/" + parts[i] : acc + "/" + parts[i];
    let st;
    try {
      st = fs.lstatSync(next);
    } catch (err) {
      if (err && (err.code === "ENOENT" || err.code === "ENOTDIR")) {
        return path.join(acc, ...parts.slice(i));
      }
      throw err;
    }
    if (st.isSymbolicLink()) {
      hops += 1;
      if (hops > 40) throw new Error("too many symbolic links");
      const target = fs.readlinkSync(next);
      if (target.includes("\0")) throw new Error("NUL in symlink target");
      const resolved = path.resolve(acc, target);
      parts = resolved.split("/").filter(Boolean).concat(parts.slice(i + 1));
      acc = "/";
      i = 0;
      continue;
    }
    acc = next;
    i += 1;
  }
  return acc;
}

function runHook(payload) {
  const res = spawnSync("/bin/sh", [HOOK_PATH], {
    input: JSON.stringify(payload),
    encoding: "utf8",
    timeout: 5000,
    maxBuffer: 1024 * 1024,
  });
  if (res.error || res.signal || res.status !== 0 || typeof res.stdout !== "string") {
    return { allow: false, verdict: "deny", reason: BLOCK_FALLBACK };
  }
  let verdict;
  try {
    verdict = JSON.parse(res.stdout.trim());
  } catch {
    return { allow: false, verdict: "deny", reason: BLOCK_FALLBACK };
  }
  if (
    !verdict ||
    typeof verdict !== "object" ||
    Array.isArray(verdict) ||
    typeof verdict.cancel !== "boolean"
  ) {
    return { allow: false, verdict: "deny", reason: BLOCK_FALLBACK };
  }
  const decision = verdict.decision;
  if (
    decision !== undefined &&
    decision !== "allow" &&
    decision !== "ask" &&
    decision !== "deny"
  ) {
    return { allow: false, verdict: "deny", reason: BLOCK_FALLBACK };
  }
  if (decision === "ask") {
    if (verdict.cancel !== true) {
      return { allow: false, verdict: "deny", reason: BLOCK_FALLBACK };
    }
    const msg =
      typeof verdict.reason === "string" && verdict.reason.length > 0
        ? verdict.reason
        : BLOCK_FALLBACK;
    return { allow: false, verdict: "ask", reason: msg };
  }
  if (verdict.cancel || decision === "deny") {
    const msg =
      typeof verdict.errorMessage === "string" && verdict.errorMessage.length > 0
        ? verdict.errorMessage
        : BLOCK_FALLBACK;
    return { allow: false, verdict: "deny", reason: msg };
  }
  return { allow: true, verdict: "allow" };
}

@@PROMPT_HELPERS@@

function deny(reason) {
  return { block: true, reason: reason || BLOCK_FALLBACK };
}

@@FILTER_HELPERS@@

function checkPaths(paths, hookTool) {
  const unique = [...new Set(paths.filter(Boolean))];
  if (unique.length === 0) return deny();
  if (hookTool === "read_files") {
    const res = runHook({
      tool_call: { name: "read_files", input: { files: unique.map((p) => ({ path: p })) } },
    });
    return res.allow ? undefined : deny(res.reason);
  }
  for (const p of unique) {
    const res = runHook({
      tool_call: { name: "editor", input: { path: p } },
    });
    if (!res.allow) return deny(res.reason);
  }
  return undefined;
}

function expandBraces(pat) {
  const m = /^([^{}]*)\{([^{}]+)\}(.*)$/.exec(pat);
  if (!m) return pat.includes("{") || pat.includes("}") ? null : [pat];
  const parts = m[2].split(",");
  if (parts.length > 16 || m[3].includes("{") || m[3].includes("}")) return null;
  return parts.map((p) => m[1] + p + m[3]);
}

export default function (pi) {
  fs.accessSync(HOOK_PATH, fs.constants.R_OK);
  const WORKTREE_PATH = trimTrailingSlash(WORKTREE_RAW);
  const WORKTREE_REAL = trimTrailingSlash(fs.realpathSync(WORKTREE_PATH));
  const READ_ROOTS_REAL = [WORKTREE_REAL].concat(
    READ_ROOTS_RAW
      .filter((p) => typeof p === "string" && p.length > 0)
      .map((p) => {
        try {
          return trimTrailingSlash(fs.realpathSync(p));
        } catch {
          return null;
        }
      })
      .filter((p) => p !== null)
  );

  function remapUnderWorktree(realPath) {
    if (realPath === WORKTREE_REAL) return WORKTREE_PATH;
    const prefix = WORKTREE_REAL === "/" ? "/" : WORKTREE_REAL + "/";
    if (realPath.startsWith(prefix)) {
      const rel =
        WORKTREE_REAL === "/" ? realPath.slice(1) : realPath.slice(WORKTREE_REAL.length + 1);
      return WORKTREE_PATH === "/" ? "/" + rel : WORKTREE_PATH + "/" + rel;
    }
    return realPath;
  }

  function resolveSingleCandidate(cand, base) {
    let s = cand;
    if (s.startsWith("@")) s = s.slice(1);
    if (s.length === 0 || s.includes("\0")) return null;
    if (s.startsWith("file://")) {
      s = fileURLToPath(s);
      if (s.includes("\0")) return null;
    }
    if (s === "~") {
      s = os.homedir();
    } else if (s.startsWith("~/")) {
      s = path.join(os.homedir(), s.slice(2));
    } else if (s.startsWith("~")) {
      return null;
    }
    if (cand.includes("..") || s.includes("..")) return null;
    const lexical = path.resolve(base, s);
    if (lexical.split("/").includes("..")) return null;
    const real = resolveRealWithSymlinks(lexical);
    return {
      lexical,
      real,
      mapped: remapUnderWorktree(real),
      lexicalMapped: remapUnderWorktree(lexical),
    };
  }

  function resolveCandidates(raw, cwd) {
    if (typeof raw !== "string" || raw.length === 0 || raw.includes("\0")) return null;
    if (raw.includes("..")) return null;
    const base = typeof cwd === "string" && cwd.length > 0 ? cwd : WORKTREE_PATH;
    const norm = raw.replace(UNICODE_SPACES, " ");
    const normCand = resolveSingleCandidate(norm, base);
    if (!normCand) return null;
    const items = [normCand];
    if (raw !== norm) {
      const litCand = resolveSingleCandidate(raw, base);
      if (!litCand) return null;
      items.push(litCand);
    }
    return {
      lexical: normCand.lexical,
      real: normCand.real,
      mapped: normCand.mapped,
      lexicalMapped: normCand.lexicalMapped,
      items,
    };
  }

  function anyGitCandidate(c) {
    return c.items.some((x) => isGitPath(x.lexical) || isGitPath(x.mapped) || isGitPath(x.real));
  }

  function allReadPaths(c) {
    return c.items.flatMap((x) => [x.lexical, x.mapped, x.real]);
  }

  function allLexRealPaths(c) {
    return c.items.flatMap((x) => [x.lexical, x.real]);
  }

  function allEditPaths(c) {
    return c.items.flatMap((x) => [x.lexicalMapped, x.mapped]);
  }

  function hasForbiddenGlobPrefix(s) {
    const t = s.trimStart();
    return t.startsWith("/") || t.startsWith("~") || t.startsWith("@") || /^file:\/\//i.test(t);
  }

  function checkGlob(rawGlob, baseDir, allowNegation) {
    if (typeof rawGlob !== "string" || rawGlob.length === 0 || rawGlob.includes("\0")) {
      return deny();
    }
    let pat = rawGlob.replace(UNICODE_SPACES, " ");
    if (rawGlob.includes("..") || pat.includes("..")) return deny();
    if (allowNegation && pat.startsWith("!")) pat = pat.slice(1);
    if (pat.length === 0 || hasForbiddenGlobPrefix(pat)) return deny();
    if (globHasDisallowedSegment(pat)) return deny();
    const patterns = [pat];
    if (rawGlob !== pat) {
      let litPat = rawGlob;
      if (allowNegation && litPat.startsWith("!")) litPat = litPat.slice(1);
      if (litPat.length === 0 || hasForbiddenGlobPrefix(litPat) || globHasDisallowedSegment(litPat)) {
        return deny();
      }
      patterns.push(litPat);
    }
    const toCheck = [];
    for (const p of patterns) {
      const expanded = expandBraces(p);
      if (!expanded) return deny();
      for (const item of expanded) {
        if (item.length === 0) continue;
        if (hasForbiddenGlobPrefix(item) || globHasDisallowedSegment(item)) return deny();
        const variants = [item];
        const trimmed = item.replace(/\*+$/, "");
        if (trimmed.length > 0 && trimmed !== item) variants.push(trimmed);
        for (const v of variants) {
          const c = resolveCandidates(v, baseDir);
          if (!c || anyGitCandidate(c)) {
            return deny();
          }
          toCheck.push(...allReadPaths(c));
        }
      }
    }
    return checkPaths(toCheck, "read_files");
  }

  function resolveSafeTarget(rawPath, baseDir, allowFileOutsideWorktree) {
    if (rawPath !== undefined && (typeof rawPath !== "string" || rawPath.length === 0)) {
      return { blocked: deny(), dir: null };
    }
    const c = resolveCandidates(rawPath === undefined ? "." : rawPath, baseDir);
    if (!c || anyGitCandidate(c)) {
      return { blocked: deny(), dir: null };
    }
    for (const item of c.items) {
      let isFile = false;
      if (allowFileOutsideWorktree) {
        try {
          isFile = fs.statSync(item.real).isFile();
        } catch {
          isFile = false;
        }
      }
      if (!isFile && !isUnderAnyRoot(item.real, READ_ROOTS_REAL)) {
        return { blocked: deny(), dir: null };
      }
    }
    const r = checkPaths(allReadPaths(c), "read_files");
    if (r) return { blocked: r, dir: null };
    return { blocked: null, dir: c };
  }

  let loop = { sig: "", count: 0, tripped: null };

  pi.on("input", () => {
    loop = { sig: "", count: 0, tripped: null };
  });

  pi.on("tool_call", (event, ctx) => {
    try {
      if (loop.tripped !== null) return deny(loop.tripped);
      if (!event || typeof event.toolName !== "string" || !event.input || typeof event.input !== "object") {
        return deny();
      }
      const input = event.input;
      const cwd = ctx && typeof ctx.cwd === "string" && ctx.cwd.length > 0 ? ctx.cwd : WORKTREE_PATH;
      switch (event.toolName) {
        case "bash":
          return handleBashToolCall(input, cwd, ctx);
        case "read": {
          const c = resolveCandidates(input.path, cwd);
          if (!c) return deny();
          return checkPaths(allReadPaths(c), "read_files");
        }
        case "edit":
        case "write": {
          const c = resolveCandidates(input.path, cwd);
          if (!c) return deny();
          const r = checkPaths(allLexRealPaths(c), "read_files");
          if (r) return r;
          return checkPaths(allEditPaths(c), "editor");
        }
        case "ls": {
          const t = resolveSafeTarget(input.path, cwd, false);
          return t.blocked || undefined;
        }
        case "find": {
          const t = resolveSafeTarget(input.path, cwd, false);
          if (t.blocked) return t.blocked;
          return checkGlob(input.pattern, t.dir.lexical, false);
        }
        case "grep": {
          if (typeof input.pattern !== "string" || input.pattern.length === 0 || input.pattern.includes("\0")) {
            return deny();
          }
          const t = resolveSafeTarget(input.path, cwd, true);
          if (t.blocked) return t.blocked;
          if (input.glob !== undefined) return checkGlob(input.glob, t.dir.lexical, true);
          return undefined;
        }
        default:
          return deny("backlot: unknown tool blocked by pi-guard");
      }
    } catch {
      return deny();
    }
  });

@@TOOL_RESULT@@

  pi.on("tool_execution_end", (event, ctx) => {
    if (!event || !event.isError) {
      loop.sig = "";
      loop.count = 0;
      return;
    }
    const content = event.result && Array.isArray(event.result.content) ? event.result.content : [];
    const text =
      typeof event.result === "string"
        ? event.result
        : content
            .filter((c) => c && c.type === "text" && typeof c.text === "string")
            .map((c) => c.text)
            .join("\n");
    const firstLine = (text.split(/\r?\n/, 1)[0] || "").trim().slice(0, 120);
    const sig = `${String(event.toolName || "unknown")}:${firstLine}`;
    if (sig === loop.sig) loop.count += 1;
    else {
      loop.sig = sig;
      loop.count = 1;
    }
    if (loop.count >= 5 && loop.tripped === null) {
      loop.tripped = sanitizeStatusMessage(
        `Aborted: ${sig} failed ${loop.count} times in a row`
      );
      if (ctx && typeof ctx.abort === "function") ctx.abort();
    }
  });

  pi.on("agent_settled", () => {
    if (loop.tripped === null) return;
    const msg = sanitizeStatusMessage(loop.tripped);
    loop = { sig: "", count: 0, tripped: null };
    if (process.env.PI_PROGRAM_STATUS !== "1") return;
    const b64 = Buffer.from(msg, "utf8").toString("base64");
    setImmediate(() => {
      process.stdout.write(`\x1b]7501;state=error:app=pi:msg=${b64}\x1b\\`);
    });
  });

  pi.on("user_bash", () => ({
    result: {
      output: "refused by backlot: interactive ! commands are disabled in guarded roles\n",
      exitCode: 1,
      cancelled: true,
      truncated: false,
    },
  }));
}
"#;
