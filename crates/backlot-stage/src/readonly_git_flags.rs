//! Flag allowlists and branch mutation lists for `readonly_git`.

#[derive(Clone, Copy)]
pub(super) enum GitLongKind {
    Boolean,
    Value,
    OptionalValue,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum GitShortKind {
    Boolean,
    OptAttached,
    TakesValue,
    LineRange,
}

pub(super) const BRANCH_MUTATIONS: &[&str] = &[
    "-d",
    "-D",
    "-m",
    "-M",
    "-c",
    "-C",
    "-u",
    "--unset-upstream",
    "--set-upstream-to",
    "--edit-description",
    "--move",
    "--copy",
    "--delete",
];

pub(super) const GIT_SAFE_LONGS_COMMON: &[&str] = &[
    "--stat",
    "--shortstat",
    "--numstat",
    "--dirstat",
    "--summary",
    "--name-only",
    "--name-status",
    "--oneline",
    "--graph",
    "--decorate",
    "--no-decorate",
    "--abbrev-commit",
    "--no-abbrev-commit",
    "--all",
    "--branches",
    "--tags",
    "--remotes",
    "--first-parent",
    "--merges",
    "--no-merges",
    "--reverse",
    "--patch",
    "--no-patch",
    "--color",
    "--no-color",
    "--color-moved",
    "--color-words",
    "--word-diff",
    "--check",
    "--no-index",
    "--cached",
    "--staged",
    "--exit-code",
    "--quiet",
    "--unified",
    "--no-ext-diff",
    "--no-textconv",
    "--output-indicator-new",
    "--output-indicator-old",
    "--output-indicator-context",
    "--full-index",
    "--binary",
    "--raw",
    "--pretty",
    "--format",
    "--date",
    "--since",
    "--after",
    "--until",
    "--before",
    "--author",
    "--committer",
    "--grep",
    "--max-count",
    "--skip",
    "--follow",
    "--find-renames",
    "--find-copies",
    "--ignore-space-change",
    "--ignore-all-space",
    "--ignore-blank-lines",
    "--no-prefix",
    "--src-prefix",
    "--dst-prefix",
    "--submodule",
    "--relative",
    "--abbrev",
    "--diff-filter",
    "--pickaxe-all",
    "--pickaxe-regex",
    "--cc",
    "--combined-all-paths",
    "--full-history",
    "--simplify-by-decoration",
    "--cherry-pick",
    "--left-right",
    "--ancestry-path",
    "--parents",
    "--boundary",
    "--help",
    "--version",
];

pub(super) fn git_long_kind(sub: &str, flag: &str) -> Option<GitLongKind> {
    if !allowed_git_long(sub, flag) {
        return None;
    }
    if matches!(
        flag,
        "--output-indicator-new"
            | "--output-indicator-old"
            | "--output-indicator-context"
            | "--format"
            | "--date"
            | "--since"
            | "--after"
            | "--until"
            | "--before"
            | "--author"
            | "--committer"
            | "--grep"
            | "--max-count"
            | "--skip"
            | "--src-prefix"
            | "--dst-prefix"
            | "--diff-filter"
    ) || (sub == "branch" && matches!(flag, "--points-at" | "--sort"))
        || (sub == "describe" && matches!(flag, "--candidates" | "--match"))
    {
        return Some(GitLongKind::Value);
    }
    if sub == "branch"
        && matches!(
            flag,
            "--merged" | "--no-merged" | "--contains" | "--no-contains"
        )
    {
        return Some(GitLongKind::OptionalValue);
    }
    Some(GitLongKind::Boolean)
}

pub(super) fn allowed_git_long(sub: &str, flag: &str) -> bool {
    if GIT_SAFE_LONGS_COMMON.contains(&flag) {
        return true;
    }
    match sub {
        "status" => matches!(
            flag,
            "--short"
                | "--branch"
                | "--porcelain"
                | "--long"
                | "--verbose"
                | "--untracked-files"
                | "--ignored"
                | "--ignore-submodules"
                | "--no-renames"
                | "--show-stash"
                | "--ahead-behind"
                | "--no-ahead-behind"
                | "--column"
                | "--no-column"
        ),
        "branch" => matches!(
            flag,
            "--list"
                | "--show-current"
                | "--verbose"
                | "--no-abbrev"
                | "--merged"
                | "--no-merged"
                | "--contains"
                | "--no-contains"
                | "--points-at"
                | "--sort"
                | "--column"
                | "--no-column"
        ),
        "rev-parse" => matches!(
            flag,
            "--show-toplevel"
                | "--git-dir"
                | "--git-common-dir"
                | "--is-inside-work-tree"
                | "--is-inside-git-dir"
                | "--is-bare-repository"
                | "--abbrev-ref"
                | "--symbolic"
                | "--symbolic-full-name"
                | "--short"
                | "--verify"
                | "--show-cdup"
                | "--show-prefix"
        ),
        "ls-files" => matches!(
            flag,
            "--deleted"
                | "--modified"
                | "--others"
                | "--ignored"
                | "--stage"
                | "--unmerged"
                | "--killed"
                | "--exclude-standard"
                | "--full-name"
                | "--error-unmatch"
                | "--deduplicate"
                | "--eol"
                | "--directory"
                | "--no-empty-directory"
                | "--resolve-undo"
        ),
        "blame" => matches!(
            flag,
            "--line-porcelain"
                | "--porcelain"
                | "--incremental"
                | "--root"
                | "--show-stats"
                | "--show-name"
                | "--show-number"
                | "--show-email"
                | "--score-debug"
        ),
        "describe" => matches!(
            flag,
            "--candidates"
                | "--exact-match"
                | "--debug"
                | "--long"
                | "--match"
                | "--always"
                | "--dirty"
                | "--broken"
        ),
        "merge-base" => matches!(
            flag,
            "--is-ancestor" | "--fork-point" | "--octopus" | "--independent"
        ),
        "rev-list" => matches!(
            flag,
            "--count" | "--left-only" | "--right-only" | "--cherry" | "--cherry-mark"
        ),
        _ => false,
    }
}

pub(super) fn git_short_kind(sub: &str, c: char) -> Option<GitShortKind> {
    match sub {
        "branch" => matches!(c, 'l' | 'a' | 'r' | 'v' | 'i' | 'q').then_some(GitShortKind::Boolean),
        "status" => match c {
            'v' | 's' | 'b' | 'z' | 'h' => Some(GitShortKind::Boolean),
            'u' | 'M' => Some(GitShortKind::OptAttached),
            _ => None,
        },
        "ls-files" => match c {
            'z' | 't' | 'v' | 'f' | 'c' | 'd' | 'm' | 'o' | 'i' | 's' | 'k' | 'u' | 'h' => {
                Some(GitShortKind::Boolean)
            }
            'x' => Some(GitShortKind::TakesValue),
            _ => None,
        },
        "describe" => (c == 'h').then_some(GitShortKind::Boolean),
        "merge-base" => matches!(c, 'a' | 'h').then_some(GitShortKind::Boolean),
        "rev-list" => match c {
            'n' => Some(GitShortKind::TakesValue),
            'q' | 'h' => Some(GitShortKind::Boolean),
            _ => None,
        },
        "cat-file" => matches!(c, 't' | 's' | 'e' | 'p').then_some(GitShortKind::Boolean),
        "rev-parse" => matches!(c, 'q' | 'h').then_some(GitShortKind::Boolean),
        "blame" => match c {
            'b' | 'f' | 'n' | 'p' | 'c' | 't' | 'l' | 's' | 'e' | 'w' | 'h' => {
                Some(GitShortKind::Boolean)
            }
            'C' | 'M' => Some(GitShortKind::OptAttached),
            'L' => Some(GitShortKind::LineRange),
            _ => None,
        },
        "log" | "show" | "diff" => {
            if matches!(
                c,
                'p' | 'u'
                    | 'z'
                    | 'R'
                    | 'a'
                    | 'b'
                    | 'w'
                    | 'q'
                    | 's'
                    | 'c'
                    | 'm'
                    | 't'
                    | 'r'
                    | 'D'
                    | 'W'
                    | 'h'
            ) || (matches!(sub, "log" | "show") && matches!(c, 'g' | 'E' | 'F' | 'P' | 'i'))
            {
                Some(GitShortKind::Boolean)
            } else if matches!(c, 'U' | 'M' | 'C' | 'B') {
                Some(GitShortKind::OptAttached)
            } else if matches!(c, 'S' | 'G' | 'I' | 'l')
                || (matches!(sub, "log" | "show") && c == 'n')
            {
                Some(GitShortKind::TakesValue)
            } else if c == 'L' && matches!(sub, "log" | "show") {
                Some(GitShortKind::LineRange)
            } else {
                None
            }
        }
        _ => None,
    }
}
