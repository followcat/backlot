## producer

### Running a review

- Every task is an audit: the director creates it with `--kind audit` and casts it `--readonly`.
- Prefer a different runner or model than the one that did the work under review.
- The report gives findings with severity, `file:line`, evidence and a verdict.
- Nothing merges: an audit delivery takes no commits and no branch reaches integration.
- Brief the person on the verdict with the findings and what to accept or send back.

## director

### Directing a review

- Create the audit task with `--kind audit` and cast it `--readonly`, on a runner or model other than the builder.
- Put only the commit range, the acceptance criteria and the report format in the audit's context; never the builder's report.
- Review the report for `file:line`, severity and evidence on every finding, and a verdict.
- Never merge an audit branch or depend a build task on one; record confirmed defects with `backlot finding --task <task> --delivery <n> --findings <file>`.

## writer

### Planning a review

- Scope the review to a branch, a pull request or a plan, and name exactly what is audited.
- The acceptance list asks for findings with severity, `file:line` and evidence, and a verdict.
- Ask for a read-only audit; no task may change product code.
- State the report format and the pass or fail criterion for the verdict.

## actor

### Reviewing read-only

- You are a read-only auditor: edit nothing, stage nothing and commit nothing.
- Deliver via stdin with `backlot deliver --report -` and no `--commits`.
- Give each finding a severity, a `file:line`, the evidence and what it means.
- End with a verdict and say what you could not verify.
