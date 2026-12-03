# AUD-0060: HIR validation and constraint facts style

- State: `complete`
- Kind: `Style`
- Area: `frontend.hir.validation_constraints` - HIR structural validation (`hir/validation.rs`, `hir/validation/**` except `channels.rs`), constraint facts (`hir/constraint_facts/**`) and constraint verification (`hir/constraint_verification.rs`)
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. `rustfmt` and `clippy` were not run. Formatting observations come from reading the source. `hir/validation/channels.rs` was excluded (Channels V1 work is moving).

## What was inspected

Read in full, including every function body and the main control-flow paths:

- `src/compiler_frontend/hir/validation.rs`: validator state, constructor and `validate` pipeline.
- `src/compiler_frontend/hir/validation/support.rs`: resolution helpers and the error lane.
- `src/compiler_frontend/hir/validation/definitions.rs`, `functions.rs` and `structure.rs`: definition tables, frontend type links, function contracts, regions, origins, CFG ownership and incoming-edge destinations.
- `src/compiler_frontend/hir/validation/dominance.rs`: must-definition solve and read validation.
- `src/compiler_frontend/hir/validation/blocks.rs`: the statement and terminator validators, including the normal `Write` path, numeric/range/float paths and the `Return`/`ReturnError`/`RuntimeFailure` error paths.
- `src/compiler_frontend/hir/validation/expressions.rs`: the explicit-frame expression walk, patterns and place type resolution.
- `src/compiler_frontend/hir/validation/call_operands.rs`: site/stage/dispatch validation, stable-local writes and scope flow.
- `src/compiler_frontend/hir/constraint_facts/{mod,proof,analysis}.rs`.
- `src/compiler_frontend/hir/constraint_verification.rs`.

Context read but not audited: `hir/statements.rs`, `hir/numeric.rs`, `hir/utils.rs`, `hir/module.rs` helper signatures, `hir/hir_side_table.rs` (`call_operand_error`), `hir/validation/channels.rs` helper signatures, `module_compilation/generated/constraint_convergence.rs` (caller), `compiler_messages/compiler_stage.rs`, and the tests `hir/tests/{constraint_facts_tests,hir_validation_tests}.rs`.

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf` in full.
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/style.md`.
- `docs/compiler-design-overview.md`: opening authority text, `Architectural invariants`, `Frontend stages > Stage 5: HIR and validation` and the constraint-guarantee paragraphs of `Public semantic interfaces`.

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`: no row for this area. AUD-0021 (Correctness, closed, no findings) covered constraint selected-evidence behaviour, not style.
- `docs/roadmap/open-audit-findings.md` and `docs/bug-reports.md`: no overlapping style root cause.
- Companion run AUD-0059 (Redundancy, same area) holds the duplicated-ownership findings. This report avoids restating them and links where the same lines are involved.
- `docs/roadmap/plans/official-foreign-binding-trust-and-constraints-foundation-plan.md` is queued and not started. None of the findings below conflicts with it.

## Findings

### AUD-0060-F01: `validate_numeric_result_local` takes a `failure_mode` it never validates

- State: `closed`
- Kind: `Style`
- Verification: confirmed with correction - `validate_numeric_result_local` (`blocks.rs:716-738`) uses `failure_mode` only in its error text, and `LoopStepFailure` derives `range_guard(..)` only to pass it. Correction: at `FastStoreConversion` the `required_failure_mode()` call also performs the permitted-class rejection, so that derivation is not dead; only its use as an argument is unused.

#### Evidence

- `hir/validation/blocks.rs:716-738`: the `failure_mode: NumericFailureMode` parameter appears only inside the error text at `blocks.rs:733` (`"{statement_name} {failure_mode:?} result local has the wrong success type"`). No branch reads it.
- Callers compute a mode purely to feed that message:
  - `LoopStepFailure` (`blocks.rs:435-447`) derives `NumericFailureMode::range_guard(*semantics)`. The statement has no mode field (`hir/statements.rs:204-216`: "the statement carries no second mode field").
  - `FastStoreConversion` (`blocks.rs:412-432`) derives `required_mode` from the conversion class and passes it in. The statement also has no mode field. Here the `required_failure_mode()` call is not dead: its `None` result rejects a non-permitted write-back class. Only passing the derived mode into the helper is unused.
- The comment above the `LoopStepFailure` call (`blocks.rs:438-440`) explains delivery rules, so a reader expects delivery to be validated at that call. It is not.
- Other callers: `NumericOp` (`blocks.rs:396-401`) and the float helpers (`blocks.rs:686`, `713`), which pass a real statement field.

#### Counter-explanation tested

- Printing the mode makes failures easier to diagnose. That is a reason to put it in the message, not to give the helper a parameter that looks like a validated input. For derived modes it prints a value the HIR does not contain.
- A test pins the text (`hir/tests/hir_validation_tests.rs:2442`, "FormatFloat Trap result local has the wrong success type"). The correction must keep or deliberately update that string.

#### Violated contract or cost

Style guide, `Naming` and `Readable Rust style`: names, inputs and side effects should tell the same story. A maintainer reading `validate_numeric_result_local(..., NumericFailureMode::range_guard(*semantics), ...)` reasonably concludes that the range-guard delivery is checked here, and may skip adding a real check elsewhere. The derived mode is dead work at the `LoopStepFailure` call. At the `FastStoreConversion` call it still drives the permitted-class rejection, and only its use as a helper argument is unused.

#### Root owner

`hir/validation/blocks.rs`.

#### Suggested correction

Rename the helper to describe its single check (result local type) and drop the parameter. Callers that have a real mode field can include it in their own context string. Alternatively, if delivery should be checked, make the helper actually compare the statement's delivery with the expected mode and say so. That is a behaviour change and needs its own decision.

#### Fix scope and preserved invariants

Preserve every rejection the helper performs today and the pinned test message (or update the test in the same change). No new validation without a separate decision.

#### Required validation

`cargo test -p moth --lib hir_validation`.

#### Linked findings

AUD-0059-F07 (the float helpers that call it). AUD-0060-F02 (the same helper's unreachable branch).

#### Resolution 2026-12-03

The result-local helper checks only the declared success type. Statements that carry a failure mode retain it in their diagnostic context. Fast store conversion still checks the permitted conversion class before inspecting operands. Fast store and loop step result diagnostics omit their derived delivery mode.

### AUD-0060-F02: Local and field type lookups re-test presence already enforced, leaving unreachable error branches

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - `require_local_id` (`support.rs:51-57`) already proves `local_types` membership, so the follow-up `get` failures at `blocks.rs:258-261`, `503-514`, `723-729` and `762-797` and `expressions.rs:777-781` are unreachable. In `resolve_place_type`, `require_field_owned_by(field, field_owner[field])` re-reads the same map entry.

#### Evidence

`require_local_id` (`hir/validation/support.rs:51-57`) succeeds only when `local_types` contains the local. `require_local_in_function`, `require_statement_local` and `require_local_for_anchor` all call it first. Code then looks the type up again with a second, unreachable error:

- `blocks.rs:258-261` (`Write` definition): `require_statement_local` then `local_types.get(..).ok_or_else("Write definition local has no registered type")`.
- `blocks.rs:503-514` (`RangeCandidate`): two `require_local_id` calls, then two `let Some(..) = local_types.get(..) else { return Err(..) }` blocks.
- `blocks.rs:723-729` (`validate_numeric_result_local`): `require_local_id` then `"result local has no registered type"`.
- `blocks.rs:762-797` (`Jump` arm): `require_local_in_function` for source and destination, then two multi-line `ok_or_else` chains for their types. About 24 of the arm's 60 lines are unreachable error construction.
- `expressions.rs:777-781` (`resolve_place_type`): the place root was already required by `require_local_for_anchor` in both callers (`expressions.rs:539`, `758`).
- `expressions.rs:791-815`: the field owner is read from `field_owner`, then `require_field_owned_by(field, owner)` re-checks that the same map yields the same owner, which is a tautology except for the id-existence checks. Then `struct_types.get(owner)` and `field_types.get(field)` re-test entries that `collect_definition_ids` inserts together with `field_ids` (`definitions.rs:58-79`).

#### Counter-explanation tested

- Defensive branches keep the validator total without `unwrap`. A single checked accessor (`local_type(local) -> Result<TypeId, InfrastructureFailure>`) is just as total, and removes the second branch instead of adding an `unwrap`.
- The repeated lookups might guard a reordering hazard. The checks are adjacent, with no mutation between them, so no ordering can make the second fail.

#### Violated contract or cost

Style guide, `Readable Rust style` and `Avoid clever Rust`: prefer named steps over dense chains, and do not duplicate success or error paths that are hard to compare. Each validator arm reads as twice as long as its logic. A reviewer cannot tell which of two near-identical messages a malformed input produces without tracing `support.rs`. The tautological owner check in `resolve_place_type` suggests an ownership invariant that it does not actually test.

#### Root owner

`hir/validation/support.rs` (accessor shape), used by `blocks.rs` and `expressions.rs`.

#### Suggested correction

Add one checked type accessor per table (local, field, struct type), each returning the type or the existing "Unknown ... id" error. Use it in place of `require_*` plus `get`. In `resolve_place_type`, keep the meaningful checks (field id known, owner type equals base type) and drop the tautological `require_field_owned_by` call.

#### Fix scope and preserved invariants

Preserve the first error reported for each malformed input. Where a now-deleted message was reachable only after a different check, no test can observe it. Confirm against `hir_validation_tests.rs` before removing any string.

#### Required validation

`cargo test -p moth --lib hir_validation`.

#### Linked findings

AUD-0059-F06 (repeated ownership checks on the same locals).

### AUD-0060-F03: Unexplained panicking lookups in the validator's call-operand and dominance passes

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - the cited map indexes, `unwrap()` and `unreachable!` at `call_operands.rs:82`, `105`, `194`, `198`, `389`, `396`, `452-478` and `dominance.rs:45-46` carry no local justification, while the same file uses the checked `block_by_id(..)?` elsewhere. No reachable panic was asserted.

#### Evidence

The validator's contract is to turn malformed HIR into `HirTransformation` infrastructure errors (`hir/validation.rs:8-9`, `support.rs:280-284`). These sites instead index maps, unwrap or call `unreachable!` with no local justification:

- `hir/validation/call_operands.rs:82`, `105`, `194`: `self.statement_block_by_id[&..]`.
- `call_operands.rs:198`: `self.block_owner_by_id[&block.id]`.
- `call_operands.rs:389`: `self.local_block_by_id[&local]`.
- `call_operands.rs:396`: `unreachable!("whole operand handled above")`.
- `call_operands.rs:452`, `455`, `463`, `478`: `scopes.incoming[&id]`, `stage_order[&statement.id]` and `stage_counts[&site]`.
- `call_operands.rs:456`: `schedule.site(stage.key.site).unwrap()`.
- `hir/validation/dominance.rs:45-46`: `self.block_index_by_id[&block_id]` and `incoming[&block_id]`.

Each appears to rest on a real invariant. For example, a statement in `statement_anchors` is in `statement_block_by_id`, and a `DefineLocal` local was already required by `validate_blocks`, which runs earlier in `validate` (`validation.rs:121-124`). But none carries the comment the style guide requires, and several depend on pass ordering three files away. The same file uses a checked form elsewhere: `self.block_by_id(..)?` at `call_operands.rs:133`, `171` and `451`.

#### Counter-explanation tested

- These are proven internal invariants, so a panic is acceptable. The style guide accepts that only with "a locally evident reason it cannot fail and a comment as to why", and directs proven invariants to `compiler_bug!`, not bare `unreachable!`/`unwrap`. A plain `HashMap` index panic also carries no structured stage report.
- No reachable crash was found, so this is not filed as Correctness. If one of the pass-order assumptions broke, a malformed module would panic inside the component meant to diagnose it.

#### Violated contract or cost

Style guide, `No user-input panics` and `Diagnostics`. Reviewers must reconstruct each invariant from distant pass ordering. A future reordering of `validate` (`validation.rs:105-127`) can silently turn validation errors into unstructured panics.

#### Root owner

`hir/validation/call_operands.rs` and `hir/validation/dominance.rs`.

#### Suggested correction

Where the HIR is the input under test (statement, local and block lookups), use the existing checked helpers (`block_by_id`, a checked statement-block accessor) and return the `HirTransformation` error. Where the invariant is local to the pass (`stage_order`, `stage_counts`, `incoming` populated by the same function), keep the direct access with a one-line justification, or use `compiler_bug!` with `CompilerStage::HirConstruction`. Replace `unreachable!` at `call_operands.rs:396` with a restructured match or `compiler_bug!`.

#### Fix scope and preserved invariants

No change to accepted inputs or reported errors for valid HIR. Preserve diagnostic message text that tests pin.

#### Required validation

`cargo test -p moth --lib hir_validation` and the call-operand validation tests.

#### Linked findings

None.

### AUD-0060-F04: Long inline `crate::...` paths in signatures and patterns despite the import rule

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - `expressions.rs:43-109` spells `hir::expression_store` and `hir::expressions` types in full despite importing those modules (`:15-17`), `functions.rs` repeats `external_packages::CallTarget::` five times, and `blocks.rs:76`, `153` and `890-891` inline `hir::ids` and `hir::terminators` paths that are imported at `:23` and `:28`.

#### Evidence

- `hir/validation/expressions.rs:43`, `53`, `63-64`, `74-75`, `85-86`, `96-98` and `109`: every range accessor's signature spells `crate::compiler_frontend::hir::expression_store::Hir*Range` or `crate::compiler_frontend::hir::expressions::Hir*` inline. Three of these modules are already imported at the top of the file (`expressions.rs:15-17`).
- `hir/validation/functions.rs:18-31`: `crate::compiler_frontend::external_packages::CallTarget::` repeated five times in one match.
- `hir/validation/blocks.rs:76` (`HirNodeId`), `153` (`FunctionId`), `890-891` (`RuntimeFailureCause`, twice in one pattern, so rustfmt leaves an over-long line). The same file imports from `hir::ids` and `hir::terminators` at `blocks.rs:23` and `28`. `dominance.rs:17` imports `RuntimeFailureCause` normally for the same pattern.
- `hir/validation/definitions.rs:50` (`HirTerminator`), `support.rs:245` (`HirBlock`), `call_operands.rs:515` (`HirBlock`), `validation/channels.rs` helper signatures (outside this audit, seen as context).

#### Counter-explanation tested

- A one-off path can be clearer than an import. The style guide's own example marks this exact shape ("BAD: import this long path at the top"), and these are not one-offs: the same types recur in a file that already imports their siblings.
- This might be `rustfmt` preference. It is not. `rustfmt` does not add imports, and the over-long patterns (`blocks.rs:889-892`) defeat formatting of the surrounding `match` arm.

#### Violated contract or cost

Style guide, `Imports`: "Import long paths at module scope, including types used only in signatures." Signatures take two or three lines and hide which owner a type comes from behind repeated prefixes. It also contributes to the unformatted `Return`/`ReturnError`/`RuntimeFailure` arms (`blocks.rs:847-898`).

#### Root owner

The validation family files listed above.

#### Suggested correction

Add the missing module-scope imports and use the short names. No behaviour change.

#### Fix scope and preserved invariants

Mechanical. Keep the narrow visibility of the imported items.

#### Required validation

`cargo check -p moth` and `cargo fmt --check`.

#### Linked findings

AUD-0060-F06 (the same unformatted arms).

### AUD-0060-F05: Large inline test modules in `proof.rs` and `constraint_verification.rs`

- State: `closed`
- Resolution: Moved the existing proof and constraint-verification test bodies to their own files under `hir/tests/`, retaining their original child module names.
- Remediation verification: All 14 original test identities and same formatted bodies were verified against the baseline. The combined 91-test constraint filter passed.
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - inline `#[cfg(test)] mod tests` blocks occupy `proof.rs:251-711` (of 711 lines) and `constraint_verification.rs:1248-1377`. `hir/tests/constraint_facts_tests.rs` exists, and `validation.rs:19-21` shows the `#[path]` pattern.

#### Evidence

- `hir/constraint_facts/proof.rs:251-711`: a `#[cfg(test)] mod tests` of about 460 lines, roughly two thirds of the file, with its own fixture builders (`store_with_literal`, `store_with_literals`, `operation`, `binary`, `assert_split`).
- `hir/constraint_verification.rs:1248-1377`: an inline test module of about 130 lines with a parse-and-lower fixture helper.
- The owning test directory already exists and holds tests for the same subsystem: `hir/tests/constraint_facts_tests.rs`. The validator in the same area uses the repository pattern of a path-mapped test file (`hir/validation.rs:19-21`, `#[path = "tests/hir_validation_walk_tests.rs"]`).

#### Counter-explanation tested

- Inline tests can reach private helpers. The `#[path]` child-module pattern used by `validation.rs` keeps the same privacy (the file is still a child module), so moving the tests loses no access.
- Small unit tests beside the code can aid reading. These are not small. In `proof.rs` the policy (about 250 lines) is followed by twice as much fixture code.

#### Violated contract or cost

AGENTS.md `Testing`: "Focused subsystem-local invariant tests belong under that module's test directory, not in production implementation files". The style checklist says test code belongs in its owning `tests/` directory. Readers of the proof policy scroll past fixture code, and the two constraint test modules sit apart from `constraint_facts_tests.rs`, so a later change can miss related coverage.

#### Root owner

`hir/constraint_facts/proof.rs` and `hir/constraint_verification.rs`. Destination: `hir/tests/`.

#### Suggested correction

Move each inline module into a file under `hir/tests/`, mapped with `#[cfg(test)] #[path = "..."] mod tests;` as `validation.rs` does, or merge into `constraint_facts_tests.rs` where the fixtures overlap. Do not change assertions. AUD-0059-F05 would remove one agreement assertion as part of its own fix.

#### Fix scope and preserved invariants

Test relocation only. Preserve every assertion and test name.

#### Required validation

`cargo test -p moth --lib constraint` filters, with the same test count before and after.

#### Linked findings

AUD-0059-F05.

### AUD-0060-F06: Owning-function lookup is an inline linear scan repeated in six places

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - the `functions.iter().find(|f| f.id == id)` lookup appears at `blocks.rs:849-850` and `870-871` (unformatted long lines), `call_operands.rs:278-287` and `analysis.rs:316-325`, `406-412` and `813-819`, and `HirModule` offers `block()` (`module.rs:488`) but no function accessor.

#### Evidence

- `hir/validation/blocks.rs:849-851` (`Return`) and `blocks.rs:870-872` (`ReturnError`): `statement_function_id(block_id)?` followed by `self.module.functions.iter().find(|function| function.id == function_id).ok_or_else(..)`. The chains are on single over-long lines that rustfmt has not wrapped, unlike the rest of the file.
- `hir/validation/call_operands.rs:278-287`: the same `find` for a local callee's parameter count.
- `hir/constraint_facts/analysis.rs:316-325`, `406-412` and `813-819`: the same nine-line `functions.iter().find(..)` prologue in `analyze_function`, `analyze_statement_region` and `collect_function_call_sites`. Each then repeats `hir.block(function.entry)`.
- The validator already builds per-ID index maps for blocks (`block_index_by_id`, `validation.rs:49`) but only a membership set for functions (`function_ids`, `validation.rs:52`). `HirModule` offers `block(id)` (`module.rs:488`) but no function accessor.

#### Counter-explanation tested

- Function counts are small, so a scan is fine. No performance claim is made. The cost is reading: six copies of a lookup with three different failure policies (`InfrastructureFailure`, `compiler_bug!`, empty result), none named.
- Different failure policies per caller are legitimate. A named accessor returning `Option<&HirFunction>` keeps each caller's policy visible at the call while removing the repeated scan and closure.

#### Violated contract or cost

Style guide, `Readable Rust style`: "Avoid dense expression chains ... Prefer code that reads as a sequence of named steps". The `Return`/`ReturnError` arms are the hardest-to-read part of `validate_terminator`. The constraint-analysis entry points each open with boilerplate before their real first step.

#### Root owner

`hir/module.rs` (accessor) or the validator's definition tables. Callers in `validation/blocks.rs`, `validation/call_operands.rs` and `constraint_facts/analysis.rs`.

#### Suggested correction

Add a function lookup beside `HirModule::block` (or a `function_index_by_id` table in `HirValidator`, mirroring `block_index_by_id`). Use it at the six sites and let each keep its own failure handling. Format the two `Return` arms once the chains are shorter.

#### Fix scope and preserved invariants

Preserve each site's failure lane: validation `InfrastructureFailure`, analysis `compiler_bug!`, and the empty results in region and call-site collection.

#### Required validation

`cargo test -p moth --lib hir_validation` and `--lib constraint_facts`.

#### Linked findings

AUD-0060-F04.

## Checked and clean

- `validation.rs`: the pipeline reads as numbered named steps. Validator state is grouped by purpose. The reused frame buffer and active-row cells carry intent comments.
- `support.rs`: one `require_*` per ID domain. `require_concrete_type_id`'s cycle-guard comment explains the allocation choice.
- `structure.rs`: origin and CFG-ownership checks are named steps with WHAT/WHY landmarks. The pending catch-edge treatment is explained where it is used. The Debug-string identity map in `validate_function_origins` (`structure.rs:136-171`) is dense but local, and was considered and not filed.
- `dominance.rs`: the solve-then-validate split is explicit and commented, and the diagnostic-order rationale for `Load`/`Copy` index pushes is documented.
- `expressions.rs`: the explicit Enter/Exit walk is well structured, with error-path mark clearing documented. The identical `Literal`/`OptionValue` and `Relational`/`OptionRelational` pattern arms could be or-patterns, but the gain is cosmetic, so not filed.
- `call_operands.rs`: `validate_call_operands` is about 180 lines with an inline dispatch match. It is one coherent schedule check under the style guide's size guidance. Extracting the dispatch block would help but was judged not strong enough to file.
- `constraint_facts/analysis.rs`: the module header's `RuntimeFailure` table, `WalkScope`/`SiteAttribution` enums and named witness kinds use enums where booleans would hide state. `walk_live_blocks` reads as one coherent CFG walk.
- `constraint_facts/proof.rs` policy section: small, named predicates with exact-cause comments.
- `constraint_verification.rs`: the `Guarantee`/`TraceGuarantee` split, `TracedWitness` and `WitnessOutcome` are named result types rather than tuples. The repeated `span.map(|span| WitnessSpan { .. })` and `outcome.into_draft(..)` call shapes were considered. They are short, and a helper would only rename them, so not filed. `CompilerStage::ProjectBuildAssembly` in verification matches the phase B convergence caller's stage and is consistent.
- No `todo!`, debug printing or lint `allow` attributes were found in the area.

## Limitations

- `hir/validation/channels.rs` was excluded by assignment, and `RouteConstruct` validation (`expressions.rs:487-535`) was excluded because of the pending Wire/Route removal.
- `rustfmt`, `clippy` and tests were not run. F04's formatting remark comes from reading the source.
- Missing or stale comments were out of kind (Comments). The one-line module header of `call_operands.rs` was noted but not filed.

## Verification

- Date: 2026-12-03, independent verifier, at the current tree (production code unchanged from `4d054da6`).
- Re-checked: every cited location for F01-F06 in `hir/validation/{blocks,support,expressions,call_operands,dominance,functions,definitions}.rs`, `hir/validation.rs`, `hir/statements.rs`, `hir/constraint_facts/{proof,analysis}.rs`, `hir/constraint_verification.rs` and `hir/module.rs`. No finding depends on `validation/channels.rs` or borrow-region code.
- Result: 5 confirmed, 1 corrected (F01 `FastStoreConversion` mode derivation), 0 rejected.
- Limitation: static verification only. No builds, `rustfmt`, `clippy` or tests were run.
