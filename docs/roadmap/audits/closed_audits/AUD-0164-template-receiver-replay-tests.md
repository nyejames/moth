# AUD-0164: Template receiver and replay tests

- State: `complete`
- Kind: `Tests`
- Area: `frontend.ast.template_receiver_replay` - Phase 6 changes from bracket and decorator intake through pending and applied receivers, immediate insert routing, slot layout and projection, formatting, TIR preparation, overlay normalisation and owned runtime handoff. Includes changed scheduling, capacity, diagnostics, tests and immediate HIR consumers. Excludes portable publication, folded maps, borrow convergence and independent splice aliasing.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `e58c867264..267827cb9a`. `just validate` passed (9,052 Moth library tests and 4,351 project outcomes), as did 931 focused tests with `benchmark_counters`, 553 template outcomes and `just test-honesty-audit`. Serial debug checks, not release qualification.

## What was inspected

Compared the original `ast/templates/tests/ordered_construction_tests.rs` and its behavioural modules, changed AST expression, cursor, scope, numeric, finalisation, runtime site and TIR tests, package and resource tests, plus the eight affected template cases. Checked assertion types, schedule pairing, the benchmark counter selection and the actual backend inventory.

## Authorities read

Testing and validation references, unified brackets B19–26, template and Markdown references, plan 6.2–6.4.

## Existing findings and active plans checked

The Phase 6 plan, audit guide and kind checklist apply. The coverage log marks the adjacent Phase 4 and 5 scopes stale. The open findings, completed reports and bug queue were checked against this boundary. The harness selection issue in AUD-0114 and empty printed slot inline-code lead are separate.

## Findings

### AUD-0164-F01: Exercise formatting of a copied pending text operand

- State: `closed`
- Kind: `Tests`
- Disposition: Candidate accepted. Exercise the formatting consumer, not the marker itself. Fixed and independently verified. The copied pending child retains a code span across the independent anchor. Losing the text classification changes the Markdown output.

#### Evidence

`tir/subtree_copy.rs:833` must retain the same formatting boundary as the completed copy at line 397. Existing source cases format before ordinary runtime-slot copying.

#### Counter-explanation tested

No source witness proved a copy precedes parent formatting today. The copy operation itself accepts pending nodes and promises a structurally equivalent graph.

#### Violated contract or cost

An isolated copy can lose inline formatting without failing the ordinary parse case.

#### Root owner

TIR copy and formatter tests.

#### Suggested correction

Check the actual Markdown paragraph around a copied pending expression, not a round trip of the marker field.

#### Fix scope and preserved invariants

Use existing remapping APIs, no new public test hooks.

#### Required validation

Run copy, numeric intake and Markdown tests.

#### Linked findings

None.

### AUD-0164-F02: Exercise declared generic text results

- State: `closed`
- Kind: `Tests`
- Disposition: Candidate accepted. Prove a declared generic result reaches the pending result-shape path. Fixed and independently verified. The pending generic call contributes a paragraph through its declared result shape. The scalar control stays bare.

#### Evidence

`template_head_parser/head_expressions.rs:78` handles both concrete types and pending result shapes. The immediate and delayed calls in `template_style_markdown_success` both use a non-generic signature.

#### Counter-explanation tested

The numeric parameter exercises pending arguments but need not project a generic result. Never force an open leaf to manufacture evidence.

#### Violated contract or cost

A closed generic text result can lose its paragraph unnoticed.

#### Root owner

Markdown case and retained generic result projection.

#### Suggested correction

Pair a generic declared text result with a pending argument and compare scalar and text output.

#### Fix scope and preserved invariants

Keep non-text scalar and structural children bare.

#### Required validation

Check the exact rendered case and a bounded pre-change witness.

#### Linked findings

None.

### AUD-0164-F03: Protect the summary of a retained control body

- State: `closed`
- Kind: `Tests`
- Disposition: Candidate accepted. Expose a slot in a retained body and compare semantic facts across installation. Fixed and independently verified. The retained condition exposes an open slot and guard before and after installation. Domain and one-time installation assertions remain.

#### Evidence

`tir/summary.rs:360` now visits the bodies of retained controls via `control_roots`. Numeric lifecycle tests build pending conditions but do not check nested summary facts.

#### Counter-explanation tested

Successful rendered replay does not isolate whether a still-pending body advertises an open slot before it completes.

#### Violated contract or cost

A summary losing the body can make a helper appear closed.

#### Root owner

Retained numeric intake and TIR summary tests.

#### Suggested correction

Exercise a real retained control with a slot in its body. Check the published slot and control facts, not just a recomputed total.

#### Fix scope and preserved invariants

Preserve domain, copy and one-time completion assertions.

#### Required validation

Run summary, numeric intake and slot composition tests.

#### Linked findings

None.

### AUD-0164-F04: Identify the exact const entry failure

- State: `closed`
- Kind: `Tests`
- Disposition: Candidate accepted. Pin the typed reason and operation in the existing failure cases. Fixed and independently verified. Overflow checks now require MOTH-RULE-0053, the integer overflow reason and the authored plus span. Skipped and discarded controls remain.

#### Evidence

`tests/ordered_construction/replay.rs:592–630` matches integer overflow by rendered substring in three entry-effect tests.

#### Counter-explanation tested

The successful skipped controls prove laziness but matching words cannot distinguish another error with similar text. Adjacent declaration tests use typed identities.

#### Violated contract or cost

Wrong error code or reason can pass and prose-only changes can break the tests.

#### Root owner

Const entry-effect assertions.

#### Suggested correction

Assert the exact evaluation code and overflow reason at the triggering operation.

#### Fix scope and preserved invariants

Keep skipped and guard-only results and both head orders.

#### Required validation

Run the ordered replay cases and verify the authored failure site.

#### Linked findings

None.

## Checked and clean

All 207 ordered cases and 54 execution assertions remain. The default lane selects 206, the counter lane 207. The eight source cases contribute ten executed backend outcomes, including HTML-Wasm for loop replay and stored insert composition. Scalar and fixed character controls and true child opacity have separate expectations.

## Limitations

Comparison by assertion and path rather than mutation testing. No assertion that every intermediate graph is reachable from current syntax.

## Verification

Independent review checked the original witness, changed owner and consumers. Focused Rust and template checks passed, as did `just validate` and `just test-honesty-audit`. This is feature-branch evidence, not release qualification. The two changed HTML fixtures passed independently. The focused rerun covered pending copy and control facts and the typed overflow site.
