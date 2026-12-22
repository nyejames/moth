# AUD-0166: Template receiver and replay comments

- State: `complete`
- Kind: `Comments`
- Area: `frontend.ast.template_receiver_replay` - Phase 6 changes from bracket and decorator intake through pending and applied receivers, immediate insert routing, slot layout and projection, formatting, TIR preparation, overlay normalisation and owned runtime handoff. Includes changed scheduling, capacity, diagnostics, tests and immediate HIR consumers. Excludes portable publication, folded maps, borrow convergence and independent splice aliasing.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `e58c867264..267827cb9a`. `just validate` passed (9,052 Moth library tests and 4,351 project outcomes), as did 931 focused tests with `benchmark_counters`, 553 template outcomes and `just test-honesty-audit`. Serial debug checks, not release qualification.

## What was inspected

Changed production comments in compiler AST, numeric intake, scope, normalisation, template parsing, TIR composition, overlays, fold, replanning and handoff. Checked `tir/{fold/{reducer,wrappers},render_unit,overlays,wrapper_sets,public_const_rebuild,slot_layout,slot_plan,summary}.rs`, slot schema rewriting and nearby changed role tests against their consumers.

## Authorities read

Comments and prose rules, template slot and child wrapper references, B19–26 and Stage 4.

## Existing findings and active plans checked

The Phase 6 plan, audit guide and kind checklist apply. The coverage log marks the adjacent Phase 4 and 5 scopes stale. The open findings, completed reports and bug queue were checked against this boundary. Earlier handoff ownership notes were retired. No matching unresolved findings in the open index.

## Findings

### AUD-0166-F01: Document insert child boundaries during publication

- State: `closed`
- Kind: `Comments`
- Disposition: Candidate accepted. Name the insert child boundary that transport must retain. Fixed and independently verified. Named the public insert-child boundary and its decorator ownership. Verified retention through binding and reconstruction.

#### Evidence

`tir/fold/reducer.rs:196` names slots and guards but not `InsertChild` in the public projection contract. `tir/public_const_rebuild.rs:481` rebuilds a distinct child.

#### Counter-explanation tested

The variant explains local decoration order, not why flattening during export would be wrong.

#### Violated contract or cost

A coalescer could discard occurrence identity and the skip-parent decision.

#### Root owner

The folded piece enum contract.

#### Suggested correction

Explain why direct text insert children survive projection.

#### Fix scope and preserved invariants

Keep local-only pieces distinct. No typed helper publication.

#### Required validation

Trace the consumer and stored insert fixtures.

#### Linked findings

None.

### AUD-0166-F02: Count pending controls as prefix boundaries

- State: `closed`
- Kind: `Comments`
- Disposition: Candidate accepted. Describe the retained control boundary as well as completed controls. Fixed and independently verified. The prefix contract now includes retained headers. Checked control selection and extraction before installation.

#### Evidence

`tir/render_unit.rs:268` lists completed loops and conditionals. The extractor also stops before a retained header that will become control flow.

#### Counter-explanation tested

The broad term control flow fits, but the explicit variant list excludes the separate retained predicate.

#### Violated contract or cost

A pending header must not be copied into its own shared prefix.

#### Root owner

`head_prefix_tir_nodes`.

#### Suggested correction

Describe the first completed or pending control, not a closed variant list.

#### Fix scope and preserved invariants

Pending ordinary expressions remain prefix operands.

#### Required validation

Compare the retained-role predicate and render-unit checks.

#### Linked findings

None.

### AUD-0166-F03: Define inherited wrappers by emission

- State: `closed`
- Kind: `Comments`
- Disposition: Candidate accepted. Distinguish structural no-output from a selected empty child. Fixed and independently verified. The overlay now distinguishes selected empty output from structural absence. Checked the conditional wrapper producer and fold consumer.

#### Evidence

`tir/overlays.rs:223` says ordinary children always wrap. `tir/wrapper_sets.rs:437` instead requests `IfChildEmits` even for a settled application with no visible guard.

#### Counter-explanation tested

Ordinary selected empty strings do wrap. They are outputs, unlike structural absence in `tir/fold/wrappers.rs:254`.

#### Violated contract or cost

A reader could restore wrappers for settled skipped applications.

#### Root owner

`TirWrapperApplicationMode`.

#### Suggested correction

Explain the two modes by emission rather than control syntax.

#### Fix scope and preserved invariants

Preserve the selected empty, skipped and fresh cases.

#### Required validation

Trace wrapper construction, fold and wrapper-context regressions.

#### Linked findings

None.

## Checked and clean

Sequence rewriting explains why node IDs survive store growth. Summary traversal describes stack balance. Slot layout explains guard ancestry. Lexical cuts explain the lifetime of captured names. Removed draft and handoff names no longer guide readers.

## Limitations

Changed comments and adjacent ownership descriptions only. Relocated but otherwise untouched test prose was not a separate copy-editing target.

## Verification

Independent review checked the original witness, changed owner and consumers. Focused Rust and template checks passed, as did `just validate` and `just test-honesty-audit`. This is feature-branch evidence, not release qualification. Review traced projection through binding and rebuild, the prefix stop before retained controls and the selected-empty wrapper path.
