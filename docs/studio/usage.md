# Working a studio by kind

A studio starts from one sentence. The producer proposes a **kind** — `fix`, `feature`,
`investigate` or `review` — and you confirm it or change it. The kind sets the flow, the
templates, the evidence and the questions you are asked, so the same cast does the right work
instead of a generic rush to code. A studio without a kind still runs; its producer proposes one
in its first briefing, and records it once you agree.

```sh
backlot studio new --title "Owed loop" --repo /home/user/acme-shop --cast cast.toml --kind fix
backlot studio kind --kind feature --reason "Binding: #12 the person chose feature"
```

`studio new --kind` writes `studio.created` with the kind. `studio kind` records a later
`studio.kind` change: you may run it, and the producer may run it to write down what you agreed
(citing the message in `reason`). `backlot status` and the summary document both show the current
kind.

## fix — a bug with a repro

- **Flow.** The first task reproduces the bug as a failing test or repro script, unless the ask
  already carries one. The briefing names the root cause in three lines. The fail-before test is
  mandatory and turns green with the fix.
- **Example.** hc-tui #87: a double render on resize. The producer asks for a failing test for the
  resize path, the director sequences the repro before the fix, and the delivery shows the test
  failing then passing.
- **Deliverable.** A branch and a PR draft (`pr.md`: title, body, CHANGELOG line), then the push
  and PR card.
- **You decide.** Only when no reproduction is possible — then you choose the shape of the fix.

## feature — a new behaviour

- **Flow.** Plan, then a direction check before dispatch — always for a plan of three tasks or
  more. Independent tasks run in parallel. Every UX choice reaches you with a recommendation.
- **Example.** The Hollywood target chip: a plan with the chip, the routing and the tests; a
  direction check; parallel tasks; a review; and a screen capture of the chip in place.
- **Deliverable.** A branch, a PR draft, and the screenshots.
- **You decide.** The direction, and each UX choice with its recommendation.

## investigate — a question, answered with evidence

- **Flow.** The plan states the question, a hypotheses table and an evidence plan. Every data
  source and access need comes to you in one ask, up front, with a recommendation. Findings carry a
  confidence level; measurements carry numbers; options carry their costs. Product code does not
  change unless you approve an option.
- **Example.** core-memory: does the stock gap come from the cache or the allocator? Measurements
  to numbers, two options with costs, no code change.
- **Deliverable.** A findings report under `reports/`.
- **You decide.** Data access, and which option to pursue.

## review — a read-only audit

- **Flow.** Every task is `--kind audit`, cast `--readonly`, preferably on a different runner or
  model than the work under review. The report gives findings with severity, `file:line`, evidence
  and a verdict. Nothing merges.
- **Example.** A review of a memory-fix branch on another model: two high-severity findings with
  `file:line` and a verdict, and the author decides what to send back.
- **Deliverable.** The findings report alone; no branch reaches integration.
- **You decide.** Accept the verdict or send the work back.

## Landing

For `fix` and `feature`, ready means the producer has written `pr.md` and asked you for the push
and PR card. That uses the existing `backlot ask --run` flow — no new mechanism:

```sh
backlot ask --run --why "open the PR for this studio" -- gh pr create --fill
```

You approve the card, the push runs, and the studio reports the result. Investigating and
reviewing studios have no landing step: their deliverable is a report, not a merge.
