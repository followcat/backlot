#!/bin/sh
# Prints how many hc-tui commits and releases backlot is behind the
# hc-tui base recorded in docs/compatibility.md.
set -eu

no_fetch=0
while [ "$#" -gt 0 ]; do
    case "$1" in
        --no-fetch) no_fetch=1 ;;
        *)
            echo "hc-tui-behind.sh: unknown argument: $1" >&2
            exit 2
            ;;
    esac
    shift
done

root=$(git rev-parse --show-toplevel)
cd "$root"

base=$(sed -n 's/.*hc-tui base: v[^ ]* (`\([0-9a-f]\{40\}\)`).*/\1/p' docs/compatibility.md | head -n 1)
if [ -z "$base" ]; then
    echo "hc-tui-behind.sh: missing hc-tui base sha in docs/compatibility.md" >&2
    exit 1
fi

remote=${HC_TUI_REMOTE:-}
if [ -z "$remote" ]; then
    if git remote get-url upstream >/dev/null 2>&1; then
        remote=upstream
    elif git remote get-url hc-tui >/dev/null 2>&1; then
        remote=hc-tui
    else
        echo "hc-tui-behind.sh: missing git remote (set HC_TUI_REMOTE or configure 'upstream' / 'hc-tui')" >&2
        exit 1
    fi
fi

target="refs/remotes/${remote}/main"
if [ "$no_fetch" -eq 0 ]; then
    # Fetch upstream tags into a separate namespace so backlot's own v* tags
    # (e.g. v0.1.0) are never rejected as clobbers.
    git fetch -q --no-tags "$remote" \
        "+refs/heads/main:${target}" \
        '+refs/tags/v*:refs/upstream-tags/v*'
fi

if ! git rev-parse --verify "${target}^{commit}" >/dev/null 2>&1; then
    echo "hc-tui-behind.sh: missing ref ${target} (run without --no-fetch)" >&2
    exit 1
fi

commits=$(git rev-list --count "${base}..${target}")
if [ "$no_fetch" -eq 0 ]; then
    tags=$(git for-each-ref \
        --merged="$target" \
        --no-merged="$base" \
        --sort=v:refname \
        --format='%(refname:lstrip=2)' \
        'refs/upstream-tags/v*')
else
    tags=$(git for-each-ref \
        --merged="$target" \
        --no-merged="$base" \
        --sort=v:refname \
        --format='%(refname:lstrip=2)' \
        'refs/upstream-tags/v*' 'refs/tags/v*' | awk '!seen[$0]++')
fi

echo "hc-tui base: $base"
echo "commits behind: $commits"
if [ -z "$tags" ]; then
    echo "releases behind: 0"
else
    count=$(printf '%s\n' "$tags" | wc -l | tr -d ' ')
    echo "releases behind: $count"
    printf '%s\n' "$tags"
fi
