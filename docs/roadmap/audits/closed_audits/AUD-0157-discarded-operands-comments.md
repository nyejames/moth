# AUD-0157: Discarded operands - comments

- State: `complete`
- Kind: `Comments`
- Area: `frontend.ast.required_template_calls` - discarded validation, static non-entry proof and expression depth and immediate consumers (Phase 5 exit delta)
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `a1b06e7d99..57dda1eb78` on `feature/wiring-official-handoff`. 865 focused Rust tests, 12 HTML/HTML-Wasm outcomes across eight primaries, 278 CLI checks (108 accepted, 170 expected refusals including two malformed positional-arity controls), `just fmt-check`, `just clippy`, `target/debug/moth check docs --terse` and `target/debug/moth build docs --release` (95 files). All passed serially. No integrated qualification.

## What was inspected

Under `src/compiler_frontend/ast/`, inspected `templates/{mod,template_folding,template_control_flow/validation,tests/ordered_construction_tests,tir/{mod,store,preparation,capacity_proof,expression_constness,expression_overlays,construction_context,fold/control_flow,slot_composition/{helpers,contributions}}}.rs`, `expressions/{expression_store,parse_expression_templates}.rs`, `const_values/resolver.rs`; ordered fixture pair and documentation delta.

## Authorities read

`AGENTS.md`, audit guide, kind index, Comments checklist, recording rules. AGENTS, audit guide/checklist/records, style and validation routes, language references, Stage 4/TIR, B11/B19–26, S10, Phase 5 exit, progress, queue, AUD-0146/0148/0150 and predecessor/verification notes.

## Existing findings and active plans checked

[Prior AUD-0150](../closed_audits/AUD-0150-template-boundaries-comments.md), open findings, audit log and bug queue. Phase 5.9 and the exit controls in the syntax migration plan. Retain existing coverage outside the affected delta.

## Findings

### AUD-0157-F01: Qualify the discarded payload accessor contract

- State: `closed`
- Kind: `Comments`

#### Evidence

`src/compiler_frontend/ast/templates/tir/preparation.rs:1310–1315` now explicitly bypasses const classification for ordinary discarded operands. The adjacent store API documentation at `tir/store.rs:786–787` still describes its result as payloads the template “owes const validation for”. That is not true of an ordinary runtime guard-only argument such as the new `cast_presence` fixture. Its payload remains available for independent capacity proof, not mandatory const eligibility. A maintainer following the accessor contract could reinstate the rejected runtime-cast behaviour or restrict the accessor to const consumers.

#### Counter-explanation tested

`needs_const_validation` preserves a potential later obligation, but `const_values/resolver.rs:323–336` requires an eligible staged const consumer before revalidation. The corrected store field explicitly qualifies eligibility. Neither establishes unconditional const validation for ordinary arguments. Unconditional const eligibility on all callers would disprove this.

#### Violated contract or cost

The claim conflates validation-only storage with compulsory const eligibility.

#### Root owner

`templates/tir/store.rs` accessor.

#### Suggested correction

Remove the unconditional const-validation description. The field already explains both readers.

#### Fix scope and preserved invariants

Comment only. Preserve recording and derived range order.

#### Required validation

Trace ordinary and required callers, discarded numeric and cast witnesses.

#### Linked findings

None.

## Triage

Accept. Only required consumers need const eligibility; the accessor is not restricted to them. Remove the redundant getter comment rather than duplicating the corrected field contract.

## Resolution

Accepted, fixed and independently verified at `45bade7668`. Removed the unconditional eligibility claim from the accessor. The retained field contract distinguishes ordinary and required checks.

All 193 ordered-construction tests passed. Formatting, docs check and docs release build passed. No production behaviour changed.

## Checked and clean

AUD-0150-F01’s revised field explanation correctly identifies both readers and excludes execution. Derived publication preserves inherited payloads. F02 accurately distinguishes structural intake and overlay fallbacks from effective skipped headers. Heap traversal, sibling-local eligibility, header bypass, continued body/head traversal and exact-view non-entry proof comments agree with their consumers.

## Limitations

Affected handoffs only. Read-only inspection and saved evidence. No integrated qualification or Phase 6 system-wide review.
