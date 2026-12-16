# AUD-0150: Template boundaries - comments

- State: `complete`
- Kind: `Comments`
- Area: `frontend.ast.required_template_calls` - structural capacity, call publication and loop capture and immediate consumers (Phase 5 exit delta)
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `d7d3b8b9d7..aa633530c6` on `feature/wiring-official-handoff`. Gate 5: 2,538 scoped Rust tests passed, 1,101 distinct CLI controls (488 successes, 613 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy`, docs check and release build (95 files). No integrated qualification or throughput claim.

## What was inspected

Changed Rust paths under `src/compiler_frontend/ast/`: `templates/tir/capacity_proof.rs`, `templates/tir/mod.rs`, `numeric_construction.rs`, `templates/create_template_node.rs`, `statements/numeric_body_completion.rs`, `const_values/binding.rs`, `const_values/const_execution/rewrite.rs`, `templates/tests/ordered_construction_tests.rs`, `templates/template_body_parser.rs`, `templates/template_control_flow/mod.rs`, `templates/template_control_flow/validation.rs`, `templates/tir/expression_overlays.rs`, `templates/tir/fold/control_flow.rs`, `templates/tir/preparation.rs`.

Additional source context under `src/compiler_frontend/ast/`: `templates/mod.rs`, `templates/tir/{store,construction_context,expression_constness,slot_composition/{helpers,contributions}}.rs`, `expressions/eval_expression/evaluator.rs`. Also inspected the fixture pair and documentation delta.

## Authorities read

`AGENTS.md`, audit guide, Comments checklist and recording instructions. Read `AGENTS.md`, audit guide, kind index, Comments checklist and recording rules; style, testing and validation routes; cheatsheet, language overview and relevant canonical templates, constants, calls, loops and fixed collections; compiler overview and data-layout routes, B11/B19–26, S10, progress, syntax Phase 5/exit and post-syntax preparation Tasks 1–2. Checked audit log, open findings, completed log, bug queue, AUD-0143, accepted AUD-0140/0142/0144 and packet/ledger evidence. Neither candidate is covered by those findings.

## Existing findings and active plans checked

[Prior AUD-0143](../closed_audits/AUD-0143-template-corrections-comments.md), open findings, audit log and bug queue. Phase 5.8 of the syntax plan and its exit rules. Reuse earlier coverage outside the delta. Leave general readiness with post-syntax preparation.

## Findings

### AUD-0150-F01: Correct the presence-only payload consumer contract

- State: `closed`
- Kind: `Comments`

#### Evidence

`src/compiler_frontend/ast/templates/tir/capacity_proof.rs:319–327` introduces a reader that invalidates `templates/tir/store.rs:197–206`. The store says const preparation consumes discarded payloads and “nothing else consumes it”. `Proof::presence_only` now reads the same range under `Unevaluated`, including ordinary runtime constructions. Preparation also traverses it outside const validation to retain numeric obligations (`preparation.rs:632–653`). A maintainer following the store contract could drop these ranges after preparation and lose mandatory independent receiver checks.

#### Counter-explanation tested

The payload still never executes or renders, but that does not make preparation its sole reader. `discarded_numeric_slot_sources_keep_independent_receiver_bounds` and `discarded_call_arguments_must_fit_without_execution` distinguish static proof from execution. This finding would be disproved if the new proof read separately retained data rather than the store range.

#### Violated contract or cost

The stated last consumer is too early. Retiring these nodes after preparation would lose static validation.

#### Root owner

`templates/tir/store.rs` presence-only range ownership.

#### Suggested correction

Update the store’s ownership comment to name preparation and independent fixed-capacity proof, retaining the exclusion from evaluation, runtime planning and HIR.

#### Fix scope and preserved invariants

Comment only. Do not change lifetime, execution or traversal.

#### Required validation

Trace the two discarded-source tests and derived version publication.

#### Linked findings

None.

### AUD-0150-F02: Describe loop-header expression IDs as caller-selected

- State: `closed`
- Kind: `Comments`

#### Evidence

`src/compiler_frontend/ast/templates/tir/expression_overlays.rs:956–966` describes the shared visitor as yielding structural expressions. The new caller at `capacity_proof.rs:581–588` supplies the effective header instead. `expression_constness.rs:167–260` substitutes overlay IDs for conditions, ranges, iterables and steps. The visitor forwards those IDs directly. Its surviving description incorrectly promises structural provenance, risking a future caller treating an effective expression as the original fallback or resolving overlays twice.

#### Counter-explanation tested

Existing overlay collection does pass a structural header and resolves overrides afterwards (`expression_overlays.rs:1475–1479`). That describes one caller, not the shared visitor’s contract. The finding would be disproved if the visitor recovered structural IDs independently of its supplied header.

#### Violated contract or cost

The shared contract cannot promise structural provenance for an effective input.

#### Root owner

`templates/tir/expression_overlays.rs` loop-header traversal.

#### Suggested correction

Describe the visitor as pairing stored sites with expressions from the supplied header in authored order. The caller chooses structural or effective input.

#### Fix scope and preserved invariants

Comment only. Do not change lifetime, execution or traversal.

#### Required validation

Trace intake, overlay collection and skipped capacity validation with effective headers.

#### Linked findings

None.

## Triage

Accept both. The proof reads the discarded range after preparation and the effective-header caller passes substituted IDs. Correct only the ownership explanations.

## Resolution

Accepted, fixed and independently verified at `57dda1eb78`. The payload-range comment names preparation and static proof rather than preparation alone. Loop-header sites accompany the expressions supplied by the caller, structural or effective.

Independent Rust and disposition review traced exact proof keys and first refusals. A separate reviewer identified the remaining range/step binding walk; final verification checked both its removal from discarded headers and the iterative intake path. Replays matched 102 new cases and then 16 header controls with exact first spans. The latter include 4,096-operation range and collection-step chains.

865 focused Rust tests, 12 HTML/HTML-Wasm outcomes across eight primaries, 278 CLI checks (108 accepted, 170 expected refusals including two malformed positional-arity controls), `just fmt-check`, `just clippy`, `target/debug/moth check docs --terse` and `target/debug/moth build docs --release` (95 files). All passed serially. No integrated qualification.

## Checked and clean

Structural-child versus independent-expression ownership, selected-tree proof retirement for growable roots, hidden consumed-source proof before replay, skipped contribution versus independent receiver, evaluator root ownership and Dec exclusions agree with their consumers. The first-entry fold comment describes the already filtered source set: composition removes guard-only payloads before constructing `head.sources`. The new HTML guard/value twin supports that distinction. No additional out-of-kind lead.

## Limitations

Read-only delta review with saved gate evidence. No integrated qualification, throughput claim, Phase 6 system-wide review, map or typed-helper publication.
