# AUD-0167: Template receiver and replay documentation

- State: `complete`
- Kind: `Documentation`
- Area: `frontend.ast.template_receiver_replay` - Phase 6 changes from bracket and decorator intake through pending and applied receivers, immediate insert routing, slot layout and projection, formatting, TIR preparation, overlay normalisation and owned runtime handoff. Includes changed scheduling, capacity, diagnostics, tests and immediate HIR consumers. Excludes portable publication, folded maps, borrow convergence and independent splice aliasing.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `e58c867264..267827cb9a`. `just validate` passed (9,052 Moth library tests and 4,351 project outcomes), as did 931 focused tests with `benchmark_counters`, 553 template outcomes and `just test-honesty-audit`. Serial debug checks, not release qualification.

## What was inspected

Changed `docs/{compiler-design-overview,unified-bracket-construction-design,bug-reports}.md`, `docs/docs/{casts/cast-syntax,template-directives/child-wrapping,templates/{child-wrappers,template-slots}}.mtf`, `docs/docs/progress/@entry.moth`, the migration plan, `audit-log.md` and `index.md`. Compared rendered casts, template directives, templates and progress with ordered routing, stored inserts and Markdown cases.

## Authorities read

Canonical template and cast pages, B19–26, compiler Stage 4, documentation style, audit log entry format and validation rules.

## Existing findings and active plans checked

The Phase 6 plan, audit guide and kind checklist apply. The coverage log marks the adjacent Phase 4 and 5 scopes stale. The open findings, completed reports and bug queue were checked against this boundary. Checked AUD-0121, AUD-0130 and AUD-0158. The plan exit summary is due at phase closure, not missing implementation status.

## Findings

### AUD-0167-F01: Use explicit code markup in the progress table

- State: `closed`
- Kind: `Documentation`
- Disposition: Candidate accepted. Use the markup recognised by the progress page. Fixed and independently verified. Rendered code markup replaces backticks for the changed terms.

#### Evidence

`docs/docs/progress/@entry.moth:246–247` uses backticks for `$fresh` and `Char`. The progress page shows those backticks.

#### Counter-explanation tested

These are template cells, not implicit Markdown. The next paragraph uses explicit inline HTML.

#### Violated contract or cost

Published text exposes source punctuation instead of code formatting.

#### Root owner

Progress template, not generated HTML.

#### Suggested correction

Use the existing code element convention.

#### Fix scope and preserved invariants

Preserve the table and source spelling.

#### Required validation

Build docs and inspect generated progress markup.

#### Linked findings

None.

### AUD-0167-F02: Distinguish application decoration from insert restrictions

- State: `closed`
- Kind: `Documentation`
- Disposition: Candidate accepted. State both wrapper scopes and distinguish character inserts. Fixed and independently verified. Progress names receiver-owned decoration and the character versus non-character restriction.

#### Evidence

In the same cell the receiver is described as wrapped and the insert restriction is stated for ordered receivers generally. The character case later permits `$fresh`.

#### Counter-explanation tested

The internal ordered lane excludes character collections, but readers see the public collection syntax. The canonical child wrapper and slot references qualify both rules.

#### Violated contract or cost

The summary can imply forwarded slots are decorated or character inserts are rejected.

#### Root owner

The support matrix.

#### Suggested correction

Say that the application is wrapped once and name non-character ordered slots explicitly.

#### Fix scope and preserved invariants

Keep character inserts and forwarded slots distinct.

#### Required validation

Compare the rendered cell, ordered decorator and named insert cases.

#### Linked findings

None.

### AUD-0167-F03: Mark invalidated coverage by kind

- State: `closed`
- Kind: `Documentation`
- Disposition: Candidate accepted. Qualify all stale kinds explicitly. Fixed and independently verified. Both affected coverage rows mark each kind stale without changing its ID or date.

#### Evidence

`docs/roadmap/audit-log.md:57–58` places a stale qualifier only after the final documentation ID despite changes to receiver intake, replay, diagnostics and tests.

#### Counter-explanation tested

A trailing marker might be read as applying to the row. Other rows and the entry format qualify individual entries.

#### Violated contract or cost

Earlier coverage looks current for materially changed paths.

#### Root owner

The two prior coverage rows.

#### Suggested correction

Qualify affected entries individually.

#### Fix scope and preserved invariants

Preserve the historic revisions, dates and report IDs. Do not claim renewed coverage outside this area.

#### Required validation

Compare every affected kind to the phase diff and log conventions.

#### Linked findings

None.

## Checked and clean

The bracket escape in the directive example renders as intended. Stored and projected insert examples distinguish direct children from grouped values. Design describes the local draft without claiming broader typed publication. Changed test-directory links resolve.

## Limitations

Public pages and developer routes touched by this phase, not a site-wide survey.

## Verification

Independent review checked the original witness, changed owner and consumers. Focused Rust and template checks passed, as did `just validate` and `just test-honesty-audit`. This is feature-branch evidence, not release qualification. The compiler built 95 files. Independent inspection confirmed the progress page renders the restriction and code terms correctly.
