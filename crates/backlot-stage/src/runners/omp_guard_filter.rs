//! JS helpers and `tool_result` defense-in-depth filter embedded into `omp-guard.js`.
//!
//! Unlike `pi`'s flat line output, `omp`'s `grep` and `glob` tools render
//! markdown-grouped directory trees (`# /abs/dir/`, `## sub/`, `### leaf/`,
//! followed by relative file names or `*line|text` match rows). This filter
//! tracks the active heading stack, validates every revealed file path against
//! `READ_ROOTS_REAL` and the role's `read_files` hook, and drops disallowed
//! entries (plus empty headings) fail-closed.

pub(super) const FILTER_HELPERS: &str = r#"const REDACTED_MSG = "backlot: tool output redacted by omp-guard";
const EMPTY_RESULTS = {
  grep: "No matches found",
  glob: "No files found matching pattern",
};
const RESULT_CHUNK_SIZE = 25;
const RESULT_CONTROL_CHARS = /[\u0000-\u001f\u007f-\u009f]/;

function makeRedactedResult() {
  return {
    content: [{ type: "text", text: REDACTED_MSG }],
    details: null,
    isError: true,
  };
}

function isGitPath(p) {
  return typeof p === "string" && /(^|\/)\.git(\/|$)/.test(p);
}

function isUnderAnyRoot(real, roots) {
  if (typeof real !== "string" || real.length === 0) return false;
  for (const root of roots) {
    if (root === "/") return true;
    if (real === root || real.startsWith(root + "/")) return true;
  }
  return false;
}

function hasDotMatchingCharClass(seg) {
  if (!seg.startsWith("[")) return false;
  let i = 1;
  if (i < seg.length && (seg[i] === "!" || seg[i] === "^")) return true;
  if (i < seg.length && seg[i] === "]") i += 1;
  while (i < seg.length) {
    const ch = seg[i];
    if (ch === "]") return false;
    if (ch === "[" && i + 1 < seg.length && seg[i + 1] === ":") return true;
    if (ch === "\\") {
      if (i + 1 >= seg.length || seg[i + 1] === ".") return true;
      i += 2;
      continue;
    }
    if (ch === ".") return true;
    if (i + 2 < seg.length && seg[i + 1] === "-" && seg[i + 2] !== "]") {
      const start = ch.charCodeAt(0);
      const end = seg[i + 2].charCodeAt(0);
      if (start <= 46 && 46 <= end) return true;
      i += 3;
      continue;
    }
    i += 1;
  }
  return true;
}

function isDisallowedGlobSegment(rawSeg) {
  if (typeof rawSeg !== "string" || rawSeg.length === 0) return false;
  const unescaped = rawSeg.replace(/\\(.)/g, "$1");
  for (const s of [rawSeg, unescaped]) {
    if (s === ".git") return true;
    if (s.startsWith("?") || (s.startsWith(".") && /[*?\[\]{}!,]/.test(s))) return true;
    if (hasDotMatchingCharClass(s)) return true;
  }
  return false;
}

function globHasDisallowedSegment(pat) {
  return (
    pat.split("/").some(isDisallowedGlobSegment) ||
    pat.split(/[\\/]/).some(isDisallowedGlobSegment)
  );
}

function parseHeading(line) {
  const m = /^(#{1,6}) (.+)$/.exec(line);
  if (!m) return null;
  return { level: m[1].length, text: m[2] };
}

function isNoticeLine(line) {
  return (
    /^\[\d+ .*limit reached.*\]$/.test(line) ||
    /^\[Showing \d+ of \d+.*\]$/.test(line) ||
    /^\[Truncated.*\]$/.test(line) ||
    /^\.\.\. \(\d+ more .*\)$/.test(line)
  );
}

function isGrepContentLine(line) {
  return (
    line === "..." ||
    line === "--" ||
    /^\*?\d+[|:\-]/.test(line)
  );
}"#;

pub(super) const TOOL_RESULT_HOOK: &str = r#"  function checkAbsCandidates(absList) {
    const allowed = new Map();
    const pending = [];
    const hasGit = (c) => isGitPath(c.lexical) || isGitPath(c.mapped) || isGitPath(c.real);
    for (const abs of absList) {
      if (typeof abs !== "string" || abs.length === 0 || RESULT_CONTROL_CHARS.test(abs)) {
        allowed.set(abs, false);
        continue;
      }
      const c = resolveCandidates(abs, WORKTREE_PATH);
      if (!c || hasGit(c)) {
        allowed.set(abs, false);
        continue;
      }
      if (!c.items.every((x) => isUnderAnyRoot(x.real, READ_ROOTS_REAL))) {
        allowed.set(abs, false);
        continue;
      }
      pending.push({ key: abs, paths: [...new Set(allReadPaths(c))] });
    }
    for (let i = 0; i < pending.length; i += RESULT_CHUNK_SIZE) {
      const chunk = pending.slice(i, i + RESULT_CHUNK_SIZE);
      const batch = chunk.flatMap((item) => item.paths);
      if (!checkPaths(batch, "read_files")) {
        for (const item of chunk) allowed.set(item.key, true);
      } else {
        for (const item of chunk) {
          allowed.set(item.key, !checkPaths(item.paths, "read_files"));
        }
      }
    }
    return allowed;
  }

  function joinHeadingStack(stack, baseDir) {
    let cur = baseDir;
    for (const seg of stack) {
      if (!seg) continue;
      if (seg.startsWith("/")) {
        cur = trimTrailingSlash(seg);
      } else {
        cur = path.resolve(cur, seg);
      }
    }
    return cur;
  }

  function filterMarkdownTree(text, toolName, baseDir, singleFileAllowed) {
    const emptyText = EMPTY_RESULTS[toolName];
    if (text === emptyText) return { text, modified: false };
    const lines = text.split("\n");
    const records = [];
    const pathSet = new Set();
    const dirStack = [];
    let currentFile = null;
    let modified = false;

    for (const line of lines) {
      if (line.length === 0) {
        records.push({ kind: "blank", line });
        continue;
      }
      if (line === emptyText || isNoticeLine(line)) {
        records.push({ kind: "meta", line });
        continue;
      }
      if (toolName === "glob" && line.startsWith("Skipped missing paths: ")) {
        const rest = line.slice("Skipped missing paths: ".length);
        const parts = rest.split(",").map((s) => s.trim()).filter(Boolean);
        let safe = parts.length > 0;
        for (const p of parts) {
          const split = splitGlobPrefix(p);
          const c = resolveCandidates(split.dir, baseDir);
          if (!c || anyGitCandidate(c) || !c.items.every((x) => isUnderAnyRoot(x.real, READ_ROOTS_REAL))) {
            safe = false;
            break;
          }
        }
        if (safe) {
          records.push({ kind: "meta", line });
        } else {
          modified = true;
        }
        continue;
      }

      const h = parseHeading(line);
      if (h) {
        const trimmed = h.text.trim();
        if (toolName === "grep" && !trimmed.endsWith("/") && h.level >= 2) {
          const parentDir = joinHeadingStack(dirStack.slice(0, h.level - 1), baseDir);
          const absFile = trimmed.startsWith("/")
            ? trimmed
            : path.resolve(parentDir, trimmed);
          pathSet.add(absFile);
          currentFile = absFile;
          records.push({ kind: "file_heading", level: h.level, line, abs: absFile });
        } else {
          dirStack.length = h.level - 1;
          dirStack.push(trimmed);
          currentFile = null;
          records.push({ kind: "dir_heading", level: h.level, line });
        }
        continue;
      }

      if (toolName === "grep") {
        if (currentFile !== null) {
          records.push({ kind: "file_body", line, abs: currentFile });
          continue;
        }
        if (singleFileAllowed && isGrepContentLine(line)) {
          records.push({ kind: "single_body", line });
          continue;
        }
        const m = /^([^:\n]+?)(?::|-)\d+(?::|-) /.exec(line);
        if (m && m[1].length > 0) {
          const absFile = m[1].startsWith("/") ? m[1] : path.resolve(baseDir, m[1]);
          pathSet.add(absFile);
          records.push({ kind: "flat_entry", line, abs: absFile });
          continue;
        }
        modified = true;
        continue;
      }

      // glob entry line (file or dir under current heading stack)
      const parentDir = joinHeadingStack(dirStack, baseDir);
      const entryText = line.trim();
      const cleanEntry = entryText.endsWith("/") ? entryText.slice(0, -1) : entryText;
      if (cleanEntry.length === 0 || cleanEntry.includes("..")) {
        modified = true;
        continue;
      }
      const absEntry = cleanEntry.startsWith("/")
        ? cleanEntry
        : path.resolve(parentDir, cleanEntry);
      pathSet.add(absEntry);
      records.push({ kind: "flat_entry", line, abs: absEntry });
    }

    const allowedMap = checkAbsCandidates([...pathSet]);
    const kept = [];
    const pendingDirHeadings = [];
    let activeFileAllowed = false;

    const flushHeadings = () => {
      for (const dh of pendingDirHeadings) kept.push(dh.line);
      pendingDirHeadings.length = 0;
    };

    for (const rec of records) {
      if (rec.kind === "dir_heading") {
        while (
          pendingDirHeadings.length > 0 &&
          pendingDirHeadings[pendingDirHeadings.length - 1].level >= rec.level
        ) {
          pendingDirHeadings.pop();
          modified = true;
        }
        pendingDirHeadings.push(rec);
        activeFileAllowed = false;
        continue;
      }
      if (rec.kind === "file_heading") {
        activeFileAllowed = allowedMap.get(rec.abs) === true;
        if (activeFileAllowed) {
          flushHeadings();
          kept.push(rec.line);
        } else {
          modified = true;
        }
        continue;
      }
      if (rec.kind === "file_body") {
        if (activeFileAllowed) kept.push(rec.line);
        else modified = true;
        continue;
      }
      if (rec.kind === "flat_entry") {
        if (allowedMap.get(rec.abs) === true) {
          flushHeadings();
          kept.push(rec.line);
        } else {
          modified = true;
        }
        continue;
      }
      if (rec.kind === "single_body") {
        flushHeadings();
        kept.push(rec.line);
        continue;
      }
      if (rec.kind === "meta") {
        if (!modified) kept.push(rec.line);
        continue;
      }
      if (rec.kind === "blank") {
        if (kept.length > 0 && kept[kept.length - 1] !== "") kept.push("");
      }
    }
    if (pendingDirHeadings.length > 0) modified = true;
    while (kept.length > 0 && kept[kept.length - 1] === "") kept.pop();

    if (!modified) return { text, modified: false };
    return { text: kept.length === 0 ? emptyText : kept.join("\n"), modified: true };
  }

  function filterToolResultEvent(event, ctx) {
    if (!event || typeof event !== "object") return makeRedactedResult();
    const toolName = event.toolName;
    if (toolName !== "grep" && toolName !== "glob") {
      return undefined;
    }
    if (event.isError === true) return undefined;
    if (!event.input || typeof event.input !== "object") return makeRedactedResult();
    if (toolName === "grep" && typeof event.input.path === "string" && isSafeLocalUri(event.input.path)) {
      return undefined;
    }
    const content = event.content;
    if (!Array.isArray(content)) return makeRedactedResult();

    const emptyText = EMPTY_RESULTS[toolName];
    const cwd = ctx && typeof ctx.cwd === "string" && ctx.cwd.length > 0 ? ctx.cwd : WORKTREE_PATH;
    let baseDir = cwd;
    let singleFileAllowed = false;

    if (toolName === "grep" && typeof event.input.path === "string" && event.input.path.length > 0) {
      const stripped = stripLineSelector(event.input.path);
      const base = resolveCandidates(stripped, cwd);
      if (!base || anyGitCandidate(base)) {
        return { content: [{ type: "text", text: emptyText }], details: null };
      }
      try {
        if (fs.statSync(base.real).isFile()) {
          singleFileAllowed =
            isUnderAnyRoot(base.real, READ_ROOTS_REAL) &&
            !checkPaths(allReadPaths(base), "read_files");
          baseDir = path.dirname(base.lexical);
        } else {
          baseDir = base.lexical;
        }
      } catch {
        baseDir = base.lexical;
      }
    }

    const outBlocks = [];
    let modified = false;
    for (const block of content) {
      if (block && block.type === "text" && typeof block.text === "string") {
        const res = filterMarkdownTree(block.text, toolName, baseDir, singleFileAllowed);
        if (res.modified) modified = true;
        outBlocks.push(res.text);
      } else {
        modified = true;
      }
    }
    if (!modified) return undefined;
    return outBlocks.length === 0
      ? { content: [{ type: "text", text: emptyText }], details: null }
      : { content: outBlocks.map((text) => ({ type: "text", text })), details: null };
  }

  pi.on("tool_result", (event, ctx) => {
    try {
      return filterToolResultEvent(event, ctx);
    } catch {
      return makeRedactedResult();
    }
  });"#;
