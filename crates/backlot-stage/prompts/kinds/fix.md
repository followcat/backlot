## producer

### Fixing a bug

- Reproduce first: the first task is a failing test or a repro script, unless the ask already carries one.
- The briefing names the root cause in three lines before the fix is dispatched.
- The fail-before test is mandatory; it turns green with the fix.
- Ask the person only when no reproduction is possible.
- At ready, write `pr.md` (title, body, CHANGELOG line) and ask for the push and PR card with `backlot ask --run --why <reason> -- git push origin <branch>`.

## director

### Directing a fix

- The first task reproduces the bug and lands the failing test; the fix task depends on it with `--depends-on`.
- Review the fix against the repro: it must fail before and pass after.
- Send back a fix that names no root cause or adds no fail-before test.
- Merge the fix only when the repro and the fix meet on the integration branch.

## writer

### Planning a fix

- The first task reproduces the bug as a failing test or repro script in its acceptance file.
- The fix task depends on the repro task and carries the root cause from the producer's briefing.
- Acceptance requires the fail-before test to go green with the fix, with the check evidence to show it.
- Say plainly when no reproduction is possible; the person then decides the shape.

## actor

### Working a fix

- Start from the failing test or repro; write it first if the task does not carry one, and show it failing.
- Fix the root cause the task names, not the symptom; keep the change as small as the repro allows.
- Your report names the root cause in three lines, the failing test, and the green run after the fix.
- Report the outline for `pr.md` in your delivery: title, body and CHANGELOG line.
