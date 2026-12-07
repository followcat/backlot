# Working a studio by kind

A studio starts from one sentence. The producer chooses a **kind** — `fix`, `feature`,
`investigate` or `review` — records it and names it in its briefing; it never stops to ask you.
You can change it any time. The kind sets the flow, the templates, the evidence and the questions
you are asked, so the same cast does the right work instead of a generic rush to code. A studio
without a kind still runs until its producer records one.

```sh
backlot studio new --title "Owed loop" --repo /home/user/acme-shop --cast cast.toml --kind fix
backlot studio kind --kind feature --reason "the ask adds a new screen"
```

`studio new --kind` writes `studio.created` with the kind. `studio kind` records a later
`studio.kind` change: the producer chooses the kind and records it with a one-line reason, without
asking you, and names it in its next briefing; you may change it any time the same way. `backlot status` and the summary document both show the current
kind.

From hc-tui's New Studio dialog the kind is the **Kind** field on step 2, beside the title and the
build brief: `let the producer choose` (the default, no `--kind`), `fix`, `feature`, `investigate`
or `review`. `space` opens the list, `←`/`→` cycle it, and a click opens it. The choice rides
`--kind <k>` on the `studio new` run — locally and over a server alike — and is never remembered:
every studio starts at the default. A studio with a kind shows a short tag beside its title — `fix`,
`feat`, `inv`, `rev` — in the STUDIOS strip, the expanded Call Sheet frames and the Lot row; a
kindless studio shows none, and at a narrow width the tag drops before the title truncates.

## fix — a bug with a repro

- **Flow.** The first task reproduces the bug as a failing test or repro script, unless the ask
  already carries one. The briefing names the root cause in three lines. The fail-before test is
  mandatory and turns green with the fix.
- **Example.** acme-shop's cart total is off by one cent after a coupon. The first task lands a
  failing test for the coupon path, the director sequences the fix after it, and the delivery shows
  the test failing then passing.
- **Deliverable.** A branch and a PR draft (`pr.md`: title, body, CHANGELOG line), then the push
  and PR card.
- **You decide.** Only when no reproduction is possible — then you choose the shape of the fix.

## feature — a new behaviour

- **Flow.** Plan, then dispatch with a direction briefing; you are asked first only when the plan
  chooses between scopes the requirement left open. Independent tasks run in parallel. Every UX
  choice reaches you with a recommendation.
- **Example.** Saved carts for acme-shop: a plan with the storage, the API and the cart page; a
  direction briefing; parallel tasks; a review; and a screen capture of the page in place.
- **Deliverable.** A branch, a PR draft, and the screenshots.
- **You decide.** A scope the requirement left open, and each UX choice with its recommendation.
  You can redirect the plan at any time with a tell.

## investigate — a question, answered with evidence

- **Flow.** The plan states the question, a hypotheses table and an evidence plan. Every data
  source and access need comes to you in one ask, up front, with a recommendation. Findings carry a
  confidence level; measurements carry numbers; options carry their costs. Product code does not
  change unless you approve an option. The producer briefs the evidence plan as it dispatches,
  without asking whether to start; redirect it any time with a tell.
- **Example.** Why did acme-shop's search get slower last week: the index or the new ranking?
  Measurements with numbers, two options with costs, no code change.
- **Deliverable.** A findings report under `reports/`.
- **You decide.** Data access, and which option to pursue.

## review — a read-only audit

- **Flow.** Every task is `--kind audit`, cast `--readonly`, preferably on a different runner or
  model than the work under review. The report gives findings with severity, `file:line`, evidence
  and a verdict. Nothing merges.
- **Example.** A review of acme-shop's checkout branch on another model: two high-severity findings
  with `file:line` and a verdict, and you decide what to send back.
- **Deliverable.** The findings report alone; no branch reaches integration.
- **You decide.** Accept the verdict or send the work back.

## Landing

For `fix` and `feature`, ready means the producer has written `pr.md` and asked you for the push
and PR card. That uses the existing `backlot ask --run` flow — no new mechanism:

```sh
backlot ask --run --why "open the PR for this studio" -- gh pr create --fill
# in a multi-member workspace, choose the member instead:
backlot ask --run --cwd beta --why "open the PR for beta" -- gh pr create --fill
```

You approve the card, the push runs, and the studio reports the result. Investigating and
reviewing studios have no landing step: their deliverable is a report, not a merge.
