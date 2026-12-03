//! `backlot guide`: backlot's own documentation, compiled into the
//! binary. Roles are told their docs come from here and never to
//! search the disk for them (field notes 1126 §4) — an agent that
//! globs for `docs/studio/guide.md` in a bound repo finds nothing and
//! raises a permission prompt for the trouble. The whole
//! `docs/studio/` directory travels, one topic per file, so a topic
//! name is the file's stem; `agents` is the agent skill the binary also
//! installs. No studio, ledger or core is touched.

use crate::cli::Fail;

/// One documentation topic: the file's stem and its compiled bytes.
struct Topic {
    name: &'static str,
    body: &'static str,
}

/// `docs/studio/*.md`, compiled in, plus the agent skill. A new file is
/// added here too — the guide test fails until it is, so the binary
/// never silently ships a partial set.
const DOCS: &[Topic] = &[
    // The Agent Skills file, also installed by `backlot skill install`
    // and found by `npx skills add followcat/backlot` — one text, three
    // deliveries.
    Topic {
        name: "agents",
        body: include_str!("../../../skills/backlot/SKILL.md"),
    },
    Topic {
        name: "design",
        body: include_str!("../../../docs/studio/design.md"),
    },
    Topic {
        name: "guide",
        body: include_str!("../../../docs/studio/guide.md"),
    },
    Topic {
        name: "hollywood",
        body: include_str!("../../../docs/studio/hollywood.md"),
    },
    Topic {
        name: "ledger",
        body: include_str!("../../../docs/studio/ledger.md"),
    },
    Topic {
        name: "limits",
        body: include_str!("../../../docs/studio/limits.md"),
    },
    Topic {
        name: "metrics",
        body: include_str!("../../../docs/studio/metrics.md"),
    },
    Topic {
        name: "panel",
        body: include_str!("../../../docs/studio/panel.md"),
    },
    Topic {
        name: "plan",
        body: include_str!("../../../docs/studio/plan.md"),
    },
    Topic {
        name: "progress",
        body: include_str!("../../../docs/studio/progress.md"),
    },
    Topic {
        name: "requests",
        body: include_str!("../../../docs/studio/requests.md"),
    },
    Topic {
        name: "requirements",
        body: include_str!("../../../docs/studio/requirements.md"),
    },
    Topic {
        name: "runners",
        body: include_str!("../../../docs/studio/runners.md"),
    },
    Topic {
        name: "server",
        body: include_str!("../../../docs/studio/server.md"),
    },
    Topic {
        name: "testing",
        body: include_str!("../../../docs/studio/testing.md"),
    },
    Topic {
        name: "usage",
        body: include_str!("../../../docs/studio/usage.md"),
    },
];

/// Every topic name the binary carries, in file-declaration order.
pub(crate) fn names() -> impl Iterator<Item = &'static str> {
    DOCS.iter().map(|t| t.name)
}

/// The first heading, without its `#` markers — a topic's one-line
/// title in the listing. A file that opens on frontmatter (the agent
/// skill) is titled by the heading after it.
fn title(body: &str) -> &str {
    body.lines()
        .find(|line| line.starts_with('#'))
        .or_else(|| body.lines().next())
        .unwrap_or_default()
        .trim_start_matches('#')
        .trim()
}

/// The lines of `body` that hold `needle`, case-insensitively, with
/// their 1-based numbers.
fn hits<'a>(body: &'a str, needle: &str) -> Vec<(usize, &'a str)> {
    let needle = needle.to_lowercase();
    body.lines()
        .enumerate()
        .filter(|(_, line)| line.to_lowercase().contains(&needle))
        .map(|(i, line)| (i + 1, line))
        .collect()
}

/// One topic's matching lines under a header naming the topic.
fn grep_topic(name: &str, body: &str, needle: &str) -> String {
    let found = hits(body, needle);
    if found.is_empty() {
        return format!("no line in '{name}' matches '{needle}'\n");
    }
    let mut out = format!("{name} — {}\n", title(body));
    for (n, line) in found {
        out.push_str(&format!("{n}: {line}\n"));
    }
    out
}

/// `backlot guide`'s whole behaviour: no topic lists them, a topic
/// prints one, and `--grep` narrows either to matching lines — over
/// every topic when none is named.
///
/// A topic's default print is an outline when the file is large
/// (S1-d): every heading plus a one-line gist of its first paragraph,
/// bounded well under the whole file. `--full` prints the file's
/// bytes exactly, so nothing is unreachable.
pub fn run_with(topic: Option<&str>, grep: Option<&str>, full: bool) -> Result<String, Fail> {
    match (topic, grep) {
        (None, None) => {
            let mut out = String::from(
                "backlot's own docs — `backlot guide <topic>` prints one, `--grep <word>` narrows it:\n",
            );
            let mut sorted: Vec<&Topic> = DOCS.iter().collect();
            sorted.sort_by_key(|t| t.name);
            for t in sorted {
                out.push_str(&format!("  {:<12} {}\n", t.name, title(t.body)));
            }
            Ok(out)
        }
        (Some(name), grep) => {
            let topic = DOCS
                .iter()
                .find(|t| t.name == name)
                .ok_or_else(|| unknown(name))?;
            Ok(match grep {
                None if full => topic.body.to_string(),
                None => topic_page(topic),
                Some(needle) => grep_topic(topic.name, topic.body, needle),
            })
        }
        (None, Some(needle)) => {
            let mut out = String::new();
            for t in DOCS {
                for (n, line) in hits(t.body, needle) {
                    out.push_str(&format!("{}:{n}: {line}\n", t.name));
                }
            }
            if out.is_empty() {
                out = format!("no guide line matches '{needle}'\n");
            }
            Ok(out)
        }
    }
}

/// A topic file this large (or larger) prints as an outline by default;
/// a smaller one is cheap enough to print whole.
const OUTLINE_FROM: usize = 8192;

/// One topic's default page: the whole file when small, otherwise an
/// outline — every heading with a one-line gist of the first paragraph
/// under it. The last line names `--full` so a reader who wants the
/// prose knows how to ask for it. The `agents` topic is the Agent
/// Skills file the binary also installs, so it always prints whole —
/// its bytes are the deliverable.
fn topic_page(topic: &Topic) -> String {
    if topic.name == "agents" || topic.body.len() <= OUTLINE_FROM {
        return topic.body.to_string();
    }
    let outline = outline(topic.body);
    format!(
        "{outline}\n— outline only; `backlot guide {} --full` prints the whole topic.\n",
        topic.name
    )
}

/// The outline of `body`: every heading line kept as-is, and under each
/// level-1/2 heading the first paragraph's first sentence, capped.
/// Fenced code is skipped — its lines are samples, not prose. A blank
/// line closes a paragraph, so a section whose first content is a code
/// fence still gets the gist of its next prose paragraph when one
/// follows; a section with no prose gets only its heading.
fn outline(body: &str) -> String {
    let mut out = String::new();
    let mut in_code = false;
    // The level-1/2 heading still owed a gist, and whether it got one.
    let mut section: Option<&str> = None;
    let mut emitted = false;
    // Prose lines of the paragraph currently being collected.
    let mut para: Vec<&str> = Vec::new();
    for line in body.lines() {
        if line.starts_with("```") {
            in_code = !in_code;
            if in_code {
                para.clear();
            }
            continue;
        }
        if in_code {
            continue;
        }
        if line.starts_with('#') {
            para.clear();
            out.push_str(line);
            out.push('\n');
            let heading = leading_hashes(line) <= 2 && leading_hashes(line) > 0;
            section = heading.then_some(line);
            emitted = false;
        } else if line.trim().is_empty() {
            if !emitted
                && section.is_some()
                && let Some(gist) = first_sentence(&para.join(" "))
            {
                out.push_str("  ");
                out.push_str(&gist);
                out.push('\n');
                emitted = true;
            }
            para.clear();
        } else if section.is_some() && !emitted {
            para.push(line);
        }
    }
    if !emitted
        && section.is_some()
        && let Some(gist) = first_sentence(&para.join(" "))
    {
        out.push_str("  ");
        out.push_str(&gist);
        out.push('\n');
    }
    out.trim_end().to_string()
}

/// How many leading `#` a heading line carries.
fn leading_hashes(line: &str) -> usize {
    line.chars().take_while(|c| *c == '#').count()
}

/// The first sentence of `text`, whitespace-flattened and capped to 160
/// characters on a word boundary with an ellipsis — a one-line gist for
/// the outline. `None` when the text has no non-blank content.
fn first_sentence(text: &str) -> Option<String> {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return None;
    }
    let sentence = match flat
        .char_indices()
        .find(|(_, c)| matches!(c, '.' | '!' | '?'))
    {
        Some((i, c)) => flat[..i + c.len_utf8()].trim().to_string(),
        None => flat,
    };
    Some(cap_chars(&sentence, 160))
}

/// `s` capped to at most `max` characters on a word boundary, with an
/// ellipsis when truncated. Counts characters, not bytes, so a UTF-8
/// heading survives.
fn cap_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max).collect();
    let cut = match cut.rfind(' ') {
        Some(i) if i > max / 4 => cut[..i].to_string(),
        _ => cut,
    };
    format!("{}…", cut.trim_end())
}

/// The refusal a mistyped topic earns, naming what is available.
fn unknown(name: &str) -> Fail {
    let mut names: Vec<&str> = names().collect();
    names.sort_unstable();
    Fail::refused(format!(
        "no such guide topic '{name}' — topics: {}",
        names.join(", ")
    ))
}
