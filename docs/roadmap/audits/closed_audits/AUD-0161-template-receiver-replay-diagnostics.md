# AUD-0161: Template receiver and replay diagnostics

- State: `complete`
- Kind: `Diagnostics`
- Area: `frontend.ast.template_receiver_replay` - Phase 6 changes from bracket and decorator intake through pending and applied receivers, immediate insert routing, slot layout and projection, formatting, TIR preparation, overlay normalisation and owned runtime handoff. Includes changed scheduling, capacity, diagnostics, tests and immediate HIR consumers. Excludes portable publication, folded maps, borrow convergence and independent splice aliasing.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `e58c867264..267827cb9a`. `just validate` passed (9,052 Moth library tests and 4,351 project outcomes), as did 931 focused tests with `benchmark_counters`, 553 template outcomes and `just test-honesty-audit`. Serial debug checks, not release qualification.

## What was inspected

In `ast/templates`, the receiver checks in `template_head_parser/{head_expressions,head_parser}.rs`, declaration ordering in `child_decorators.rs` and `template_body_parser.rs`, and `tir/{slot_layout,store,subtree_copy,slot_composition/{head_receiver,contributions,schema}}.rs`. Followed their errors through `compiler_messages/{diagnostics/{families/templates,reason_keys,reasons},render/templates}.rs`, `ast/module_ast/finalization/normalize_ast.rs`, the ordered diagnostics and parser TIR malformed tests.

## Authorities read

Compiler Stage 4, compiler data layout (compact facts, labels, type display), style guide diagnostics, unified brackets B19–26 and template slots.

## Existing findings and active plans checked

The Phase 6 plan, audit guide and kind checklist apply. The coverage log marks the adjacent Phase 4 and 5 scopes stale. The open findings, completed reports and bug queue were checked against this boundary. The deferred general return mismatch in the bug queue is a different producer. The earlier receiver audits do not cover these unified call sites.

## Findings

### AUD-0161-F01: Report both wrapper output types

- State: `closed`
- Kind: `Diagnostics`
- Disposition: Candidate accepted. The mismatch already owns both result types. Retain the reason and authored site. Fixed and independently verified. The mismatch keeps its reason, primary site and declaration label. Three CLI failures name `[Bool]`, `[String]` or `String` as expected and `[I32]` as found.

#### Evidence

At `template_head_parser/head_expressions.rs:318`, `install_receiver` omits both available types. With `wrap #[I32] = [:[$slot = [7]]]`, `moth check . --terse` on a second line `result #[Bool] = [wrap:]` or `make {v I32 -> [String]: return [wrap, v:]}` reports only incompatible output at 2:19 or 2:34. A String destination gives the same text.

#### Counter-explanation tested

The label identifies the declaration, not the expected return or surrounding construction. The renderer already formats both facts when present.

#### Violated contract or cost

The reader cannot tell which types conflict, especially at a distant return annotation.

#### Root owner

`install_receiver`, not the slot renderer.

#### Suggested correction

Pass caller and wrapper result types to the typed slot constructor.

#### Fix scope and preserved invariants

Keep MOTH-RULE-0052, receiver_output_mismatch, the primary cover, previous declaration label and earlier ordered restriction.

#### Required validation

Extend `typed_receiver_compatibility_precedes_slot_composition` and compare the three CLI witnesses.

#### Linked findings

None.

## Checked and clean

The retired inferred-decorator restriction left no reason, code or render arm. The first raw text span waits for the ordered decision. Stored and projected inserts retain use-site names and spans. Duplicate receivers, spread and routed argument errors keep their reason and related label. Failed retained calls stay on the source lane.

## Limitations

Checked diagnostics, not the legality of every source form or wording outside these changed owners.

## Verification

Independent review checked the original witness, changed owner and consumers. Focused Rust and template checks passed, as did `just validate` and `just test-honesty-audit`. This is feature-branch evidence, not release qualification. Independent replay reported MOTH-RULE-0052 at 2:19 and both types. The Rust regression also checks the previous declaration.
