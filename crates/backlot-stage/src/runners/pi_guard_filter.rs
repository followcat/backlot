//! JS helpers and `tool_result` defense-in-depth filter embedded into `pi-guard.js`.

pub(super) const FILTER_HELPERS: &str = r#"const REDACTED_MSG = "backlot: tool output redacted by pi-guard";
const EMPTY_RESULTS = {
  grep: "No matches found",
  find: "No files found matching pattern",
  ls: "(empty directory)",
};
const RESULT_CHUNK_SIZE = 25;
const RESULT_CONTROL_CHARS = /[\u0000-\u001f\u007f-\u009f]/;

const NOTICE_PATTERNS = {
  grep: [
    /^\d+ matches? limit reached(?:\. Use limit=\d+ for more, or refine pattern)?/,
    /^[0-9.]+[A-Za-z]* limit reached/,
    /^Some lines truncated to \d+ chars\. Use read tool to see full lines/,
  ],
  find: [
    /^\d+ results? limit reached(?:\. Use limit=\d+ for more, or refine pattern)?/,
    /^[0-9.]+[A-Za-z]* limit reached/,
  ],
  ls: [
    /^\d+ entr(?:y|ies) limit reached(?:\. Use limit=\d+ for more)?/,
    /^[0-9.]+[A-Za-z]* limit reached/,
  ],
};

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

function isCleanRelPath(rel, allowTrailingSlash, singleSegmentOnly) {
  if (typeof rel !== "string" || rel.length === 0 || RESULT_CONTROL_CHARS.test(rel)) return false;
  const trimmed = allowTrailingSlash && rel.endsWith("/") ? rel.slice(0, -1) : rel;
  if (trimmed.length === 0 || trimmed.startsWith("/") || trimmed.includes("\\")) return false;
  const segs = trimmed.split("/");
  if (singleSegmentOnly && segs.length > 1) return false;
  for (const seg of segs) {
    if (seg.length === 0 || seg === "." || seg === "..") return false;
  }
  return true;
}

function isValidNotice(noticeBody, toolName) {
  const pats = NOTICE_PATTERNS[toolName];
  if (!pats || noticeBody.length === 0) return false;
  let rest = noticeBody;
  let count = 0;
  while (rest.length > 0) {
    let matched = false;
    for (const re of pats) {
      const m = re.exec(rest);
      if (m) {
        count += 1;
        rest = rest.slice(m[0].length);
        if (rest.length > 0) {
          if (!rest.startsWith(". ")) return false;
          rest = rest.slice(2);
          if (rest.length === 0) return false;
        }
        matched = true;
        break;
      }
    }
    if (!matched) return false;
  }
  return count > 0;
}

function splitOutputNotice(text, toolName) {
  const m = /\n\n\[([^\]\n]+)\]$/.exec(text);
  if (!m || !isValidNotice(m[1], toolName)) {
    return { body: text, notice: null };
  }
  return { body: text.slice(0, m.index), notice: m[1] };
}

function parseGrepSplits(line) {
  if (typeof line !== "string" || line.length === 0) return null;
  const re = /(:|-)(\d+)\1 /g;
  const prefixes = [];
  const allSplits = [];
  let prevEnd = 0;
  let m;
  while ((m = re.exec(line)) !== null) {
    const rel = line.slice(0, m.index);
    if (rel.length > 0 && Number(m[2]) >= 1) {
      prefixes.push(rel);
      allSplits.push(rel);
      if (prevEnd > 0 && m.index > prevEnd) {
        const inner = line.slice(prevEnd, m.index);
        if (inner.length > 0) allSplits.push(inner);
        const trimmed = inner.trimStart();
        if (trimmed.length > 0 && trimmed !== inner) allSplits.push(trimmed);
      }
      prevEnd = m.index + m[0].length;
    }
    re.lastIndex = m.index + 1;
  }
  return prefixes.length > 0 ? { prefixes, allSplits } : null;
}"#;

pub(super) const TOOL_RESULT_HOOK: &str = r#"  function resolveLiteralCandidate(baseDir, cleanRel) {
    const lexical = path.resolve(baseDir, cleanRel);
    try {
      const real = resolveRealWithSymlinks(lexical);
      if (RESULT_CONTROL_CHARS.test(real)) return null;
      return { lexical, real, mapped: remapUnderWorktree(real) };
    } catch {
      return null;
    }
  }

  function isNonDirFile(abs) {
    try { return !fs.statSync(abs).isDirectory(); } catch {
      try { return !fs.lstatSync(abs).isDirectory(); } catch { return false; }
    }
  }

  function literalNonDirExists(base, rel) {
    if (!isCleanRelPath(rel, false, false)) return false;
    return (
      isNonDirFile(path.resolve(base.real, rel)) ||
      (base.lexical !== base.real && isNonDirFile(path.resolve(base.lexical, rel)))
    );
  }

  function evaluateResultRelPaths(relSet, base, toolName) {
    const allowed = new Map();
    const pending = [];
    const allowTrailingSlash = toolName !== "grep";
    const singleSegmentOnly = toolName === "ls";
    const hasGit = (c) => isGitPath(c.lexical) || isGitPath(c.mapped) || isGitPath(c.real);

    for (const rel of relSet) {
      if (!isCleanRelPath(rel, allowTrailingSlash, singleSegmentOnly)) {
        allowed.set(rel, false);
        continue;
      }
      const cleanRel = allowTrailingSlash && rel.endsWith("/") ? rel.slice(0, -1) : rel;
      const c = resolveLiteralCandidate(base.real, cleanRel);
      if (!c || hasGit(c) || !isUnderAnyRoot(c.real, READ_ROOTS_REAL)) {
        allowed.set(rel, false);
        continue;
      }
      const checkList = [c.lexical, c.mapped, c.real];
      if (base.lexical !== base.real) {
        const lexJoined = resolveLiteralCandidate(base.lexical, cleanRel);
        if (!lexJoined || hasGit(lexJoined)) {
          allowed.set(rel, false);
          continue;
        }
        checkList.push(lexJoined.lexical, lexJoined.mapped, lexJoined.real);
      }
      pending.push({ rel, paths: [...new Set(checkList)] });
    }

    for (let i = 0; i < pending.length; i += RESULT_CHUNK_SIZE) {
      const chunk = pending.slice(i, i + RESULT_CHUNK_SIZE);
      const batchPaths = chunk.flatMap((item) => item.paths);
      if (!checkPaths(batchPaths, "read_files")) {
        for (const item of chunk) allowed.set(item.rel, true);
      } else {
        for (const item of chunk) {
          allowed.set(item.rel, !checkPaths(item.paths, "read_files"));
        }
      }
    }
    return allowed;
  }

  function filterToolResultEvent(event, ctx) {
    if (!event || typeof event !== "object") return makeRedactedResult();
    const toolName = event.toolName;
    if (toolName !== "grep" && toolName !== "find" && toolName !== "ls") {
      return undefined;
    }
    if (event.isError === true) return undefined;
    if (!event.input || typeof event.input !== "object") return makeRedactedResult();
    const content = event.content;
    if (!Array.isArray(content)) return makeRedactedResult();

    const emptyText = EMPTY_RESULTS[toolName];
    const cwd = ctx && typeof ctx.cwd === "string" && ctx.cwd.length > 0 ? ctx.cwd : WORKTREE_PATH;
    const rawPath = event.input.path === undefined ? "." : event.input.path;
    const textBlocks = [];
    let modified = false;
    for (const block of content) {
      if (block && block.type === "text" && typeof block.text === "string") {
        textBlocks.push(block.text);
      } else {
        modified = true;
      }
    }
    if (textBlocks.length === 0) {
      return { content: [{ type: "text", text: emptyText }], details: null };
    }

    if (typeof rawPath !== "string" || rawPath.length === 0 || rawPath.includes("\0")) {
      return { content: [{ type: "text", text: emptyText }], details: null };
    }
    const base = resolveCandidates(rawPath, cwd);
    let isSingleFile = false;
    if (toolName === "grep" && base) {
      try {
        isSingleFile = fs.statSync(base.real).isFile();
      } catch {
        isSingleFile = false;
      }
    }
    const baseSafe =
      base &&
      !isGitPath(base.lexical) &&
      !isGitPath(base.mapped) &&
      !isGitPath(base.real) &&
      (isSingleFile || isUnderAnyRoot(base.real, READ_ROOTS_REAL)) &&
      !checkPaths([base.lexical, base.mapped, base.real], "read_files");

    if (!baseSafe) {
      const allEmpty = textBlocks.every((t) => t === emptyText);
      if (allEmpty && !modified) return undefined;
      return { content: [{ type: "text", text: emptyText }], details: null };
    }

    const expectedSingleNames = isSingleFile
      ? new Set([
          path.basename(base.lexical),
          path.basename(base.mapped),
          path.basename(base.real),
        ].filter(Boolean))
      : null;

    const parsedBlocks = [];
    const relSet = new Set();
    for (const text of textBlocks) {
      if (text === emptyText) {
        parsedBlocks.push({ isEmptyLiteral: true, text, notice: null, dropped: false, entries: [] });
        continue;
      }
      const { body, notice } = splitOutputNotice(text, toolName);
      const rawLines = body.length === 0 ? [] : body.split("\n");
      const entries = [];
      let blockDropped = false;
      for (const line of rawLines) {
        if (toolName === "grep") {
          const parsed = parseGrepSplits(line);
          if (!parsed) {
            blockDropped = true;
            modified = true;
            continue;
          }
          let checks = parsed.prefixes;
          if (!isSingleFile) {
            if (literalNonDirExists(base, parsed.prefixes[0])) {
              checks = [parsed.prefixes[0]];
              for (let k = 1; k < parsed.prefixes.length; k += 1) {
                if (literalNonDirExists(base, parsed.prefixes[k])) checks.push(parsed.prefixes[k]);
              }
            } else {
              checks = parsed.allSplits;
            }
            for (const rel of checks) relSet.add(rel);
          }
          entries.push({ line, prefixes: parsed.prefixes, checks });
        } else {
          if (line.length === 0) {
            blockDropped = true;
            modified = true;
            continue;
          }
          relSet.add(line);
          entries.push({ line, rel: line });
        }
      }
      parsedBlocks.push({ isEmptyLiteral: false, text, notice, dropped: blockDropped, entries });
    }

    const allowedMap = !isSingleFile ? evaluateResultRelPaths(relSet, base, toolName) : null;
    const outBlocks = [];
    for (const pb of parsedBlocks) {
      if (pb.isEmptyLiteral) {
        outBlocks.push(pb.text);
        continue;
      }
      const kept = [];
      let dropped = pb.dropped;
      for (const entry of pb.entries) {
        const ok = isSingleFile
          ? entry.prefixes.some(
              (rel) => !RESULT_CONTROL_CHARS.test(rel) && expectedSingleNames.has(rel)
            )
          : toolName === "grep"
            ? entry.checks.every((rel) => allowedMap.get(rel) === true)
            : allowedMap.get(entry.rel) === true;
        if (ok) {
          kept.push(entry.line);
        } else {
          dropped = true;
          modified = true;
        }
      }
      if (kept.length > 0) {
        if (pb.notice !== null && dropped) modified = true;
        outBlocks.push(
          pb.notice !== null && !dropped ? `${kept.join("\n")}\n\n[${pb.notice}]` : kept.join("\n")
        );
      } else if (pb.notice !== null || pb.entries.length > 0) {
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
