# AUD-0194: Structural slot composition comments

- State: `complete`
- Kind: `Comments`
- Area: `frontend.ast.structural_slot_composition` - Phase 8B slot keyword grammar, slot loop V1 enforcement and the removal of child decoration across parsing, TIR, runtime plans, handoff, HIR and publication, with migrated packages, docs, editors and corpus.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `951aaebf9`. `just validate` passed with 8,947 library tests, 4,389/4,389 integration cases and a clean docs check. `just test-honesty-audit` passed. Clippy reports only two pre-existing lints in header tests. VS Code tokenization tests fail on the pinned VS Code version in this environment.

## What was inspected

`git diff 9dcc0cff7 951aaebf9` scoped to Phase 8B. Reviewed changed local explanations, checked the opening documentation of surviving changed Rust files and traced retained statements about removed machinery against the new owners. The file set is reproducible with `git diff --name-only --diff-filter=AMR 9dcc0cff7 951aaebf9`. This is coverage of the changed responsibilities, not every older comment in those files.

- Grammar and support: `crates/moth-lexical/src/`, MON reader tests, CLI scaffold, `src/builder_surface/definition.rs`, build config, resource and entry tests. Under `src/compiler_frontend/`: keywords, tokenisation, retained scans and header tests, `style_directives/`, `compiler_messages/diagnostics/` and rendering, builder root slots, expression, statement and module emission placement checks.
- Under `src/compiler_frontend/ast/templates/` (paths below are relative to this directory unless qualified): `mod.rs`, construction and build state, `template.rs`, pending declarations, head and body parsers, control flow, render units, folding, `template_slots/runtime_plan/`, `runtime_handoff.rs` and associated tests. `tir/` module map, IDs, references, store, nodes, overlays, views, construction, contribution shape, copying, expression walks, preparation, capacity, slot layout, composition and plans, `fold/`, public rebuild, handoff materialisation and changed tests.
- Publication and consumption: binding, import projection, AST finalisation, `folded_template.rs`, `folded_value.rs`, direct projection, instrumentation, HIR template lowering and tests. Followed the comments through the source/site handoff and compared local and imported declarations in `typed_slot_publication`.
- Migrated source comments in changed packages, benchmarks and integration inputs, including `template_slot_defaults_runtime_application`, `slot_loop_*`, `template_runtime_*`, `template_supplied_*` and `template_slot_loop_*`. Checked editor comment changes in the Tree-sitter grammar, guests and editor adapters. Used fixture expectations as context, not as proof of execution.

## Authorities read

`AGENTS.md`, the audit guide, kind index, Comments checklist and report schema. Style guide, especially “Comments as reading landmarks”, testing location and assertion guidance, validation scope and documentation gate. Language cheatsheet, language overview, template and directive slot-loop references and directive slot rules. Compiler design invariants, public interfaces, Templates and TIR and HIR boundary, build design invariants and builder slots. Unified bracket design §§10–12, 19–22 and 25, progress matrix template rows and structural slot-loop evidence, especially the migration controls and 8B results.

## Existing findings and active plans checked

Checked the audit log, open findings, bug queue, roadmap and syntax plan working rules and Phase 8B. No earlier row for this exact area. AUD-0173-F01 closed a different equivalence claim in the now deleted wrapper-set module. AUD-0187 covered the previous publication model. Neither tracks the surviving comments below. The deferred source-comment grammar, broader slot-loop operations and queued const-call and whitespace issues are not findings here.

## Findings

### AUD-0194-F01: Exact-view comments still promise a wrapper overlay and transition

- State: `closed`
- Disposition: Candidate accepted at triage, fixed and verified independently. Describe parsed and composed child contexts separately.
- Kind: `Comments`
- Severity: Medium

#### Evidence

`tir/overlays.rs:157,190` calls each payload one of three dimensions. `tir/view.rs:284-286` says a composed child can authorise a wrapper dimension. `tir/mod.rs:15-18` lists a separate wrapper transition. The diff removes that payload, `TirView::wrapper` and the wrapper branch of `structural_transition_context`. `TemplateViewContext` at `overlays.rs:217-222` has only expression and slot-resolution IDs. `view.rs:102-114,282-324` preserves the parent expression overlay on structural descent and distinguishes source/helper and nested-value transitions.

#### Counter-explanation tested

Receiving wrappers still exist, but their existence does not add an identity dimension. A third field, lookup or distinct wrapper transition would disprove this. None survives. The correct list in `ast/templates/mod.rs:23-28` contradicts rather than repairs the local guidance.

#### Violated contract or cost

B19–20 and the exact-view contract require a single effective read authority. A maintainer following the payload or child documentation could look for a missing override or reintroduce a redundant identity during copying.

#### Root owner

`tir/{overlays,view,mod}.rs`.

#### Suggested correction

Delete the numeric claims and the wrapper transition entry. Describe the expression authority and when a child can supply its own slot resolution. Do not infer a parsed child's inherited slot policy from these stale comments.

#### Fix scope and preserved invariants

Prose only. Preserve both surviving dimensions, phase checks, copied-site identity and all transitions.

#### Required validation

Compare the revised map and payload comments with `TemplateViewContext`, `structural_transition_context`, the four view transitions and `tir/tests/view_tests.rs:647-777`.

#### Linked findings

None. The separate parsed-child inheritance discrepancy is outside Comments.

### AUD-0194-F02: The fold helper still describes virtual slot insertion

- State: `closed`
- Disposition: Candidate accepted at triage, fixed and verified independently. Describe structural routing, not virtual insertion.
- Kind: `Comments`
- Severity: Low

#### Evidence

`tir/fold/reducer.rs:2692-2697` says wrapper and aggregate reducers pass an insertion down to handle “slots or aggregate markers”. Phase 8B deleted `FoldInsertion::Slot` and `OrderedSlot`. Only `None` and `Aggregate` remain at lines 1063-1074. The child dispatch at 1705-1711 selects this helper for the active insertion and `AggregateOutput` consumes it at 1931-1946.

#### Counter-explanation tested

An aggregate wrapper may contain ordinary slots, but they are not substituted by this insertion. A slot insertion variant or slot match consuming the borrowed output would disprove the finding. The enum documents the distinction correctly, far from the contradictory helper.

#### Violated contract or cost

The helper directs readers to the fold traversal for a substitution that now belongs to composition. It obscures why the traversal must retain the completed aggregate through child references.

#### Root owner

`tir/fold/reducer.rs`, `fold_child_template_with_insertion`.

#### Suggested correction

Explain only that the completed loop output must remain available to nested `AggregateOutput` markers.

#### Fix scope and preserved invariants

Comment only. Keep the normal child path, aggregate projection and no-output handling unchanged.

#### Required validation

Compare the helper with its caller, the complete `FoldInsertion` match and `tir/fold/wrappers.rs:123` onwards.

#### Linked findings

None.

### AUD-0194-F03: Runtime planning claims to return the owned HIR handoff

- State: `closed`
- Disposition: Candidate accepted at triage, fixed and verified independently. Distinguish runtime planning from handoff.
- Kind: `Comments`
- Severity: Medium

#### Evidence

`template_slots/runtime_plan/mod.rs:3-8` says the planner returns neutral owned handoff shapes. Its entry point at lines 40-46 returns `Result<TemplateIrId, TemplateError>`. Lines 112-124 commit the plan and return a derived TIR root. `tir/handoff_materialization.rs:315-353` later reads that plan and builds `OwnedRuntimeSlotApplicationHandoff`. The HIR consumer is `src/compiler_frontend/hir/hir_expression/templates/slot_application.rs`.

#### Counter-explanation tested

This could describe the eventual result of the entire AST pipeline, but the header expressly assigns the return to this planner. An owned return or conversion inside the module would support that reading. Instead, the function's own explanation at lines 36-39 names a later consumer.

#### Violated contract or cost

A reader starting at the module map is told to cross the AST/HIR boundary before preparation. That would put ownership of the neutral payload in two places.

#### Root owner

`template_slots/runtime_plan/mod.rs` module documentation.

#### Suggested correction

Name the TIR root as the result, `sources` and `sites` as the planning steps and `tir/handoff_materialization.rs` as the subsequent producer of owned data.

#### Fix scope and preserved invariants

Header only. Preserve module-local plans, nested plan isolation, capture order and the existing owned HIR boundary.

#### Required validation

Follow the return type and commit through the materialiser to the HIR consumer. Confirm the header distinguishes plan storage from owned conversion.

#### Linked findings

None.

### AUD-0194-F04: Slot keyword comments blur registry ownership and omit a span producer

- State: `closed`
- Disposition: Candidate accepted at triage, fixed and verified independently. Correct registry ownership and list the missing span source.
- Kind: `Comments`
- Severity: Low

#### Evidence

`tir/node.rs:280,299` calls `if from` and `in` directives. `tir/store.rs:162,546` calls the saved `in` site a directive span. `template_build_state.rs:27-31` and `template.rs:320-328` describe the placement span as `$note` or `if from` only. `template_head_parser/head_parser.rs:1479,2137-2159` also writes it for plain `from`, separately from the `$name` registry dispatch at 2214-2230. `core_directives.rs:672-674` writes the note site and `create_template_node.rs:1885` transfers the field.

#### Counter-explanation tested

The diagnostic family and some field names legitimately retain “directive”. They do not make the new forms registry entries. `style_directives/mod.rs:16-21` explicitly distinguishes them. Even if only the note and guard rejection paths read the stored span, the field is also populated for a slot read. Exclusive writes by those two paths or registry dispatch for `in` and guards would disprove the corresponding claims.

#### Violated contract or cost

A maintainer tracing a misplaced keyword could start in the formatter registry or assume a populated span identifies a comment or guard. The field is not a discriminator.

#### Root owner

Template build state and handle documentation, TIR node and insert-site documentation.

#### Suggested correction

Use “guard”, “insert” and “keyword site” where describing the grammar. Distinguish the forms that record the span from the placement errors that consume it.

#### Fix scope and preserved invariants

Comments only. No renaming, diagnostic reclassification, new registry entries or span changes.

#### Required validation

Compare both field comments with the three writes, transfer and expression, fragment and statement rejection paths. Check against the structural keyword registry exclusion test.

#### Linked findings

None.

### AUD-0194-F05: Migrated witnesses still claim to exercise child decoration

- State: `closed`
- Disposition: Candidate accepted at triage, fixed and verified independently. Describe the migrated slot witnesses without claiming decoration. The whitespace selection fix is separate correctness work.
- Kind: `Comments`
- Severity: Medium

#### Evidence

`tests/cases/typed_slot_publication/input/@entry.moth:42,67` describes decorator harvesting and one child inside a decorator. Lines 43-44 explicitly forward `flag` and lines 68-69 supply one composed string to a `[String]` loop (`input/lib/@mod.moth:6,32`). The expected `<q>ab/<q>ab` reflects one element. `tests/cases/template_slot_defaults_runtime_application/input/@entry.moth:17-20,26-35` still describes a child wrapper and output-conditioned before/after wrappers. `rows` is now a slot loop and `probe` has literal `<seen>` tags around `[from]`. `benchmarks/adversarial/template-render-plan-churn.moth:2-3` advertises before/after wrappers, but lines 47-51 and 88 use explicitly nested receivers.

#### Counter-explanation tested

Fixture names can preserve migration history. These comments instead describe the current mechanism. A list passed as one child can now yield several iterations, and the probe's literal tags do not themselves test whether a child emitted. A surviving per-child operation or a probe whose tags actually depend on emission would change this assessment. Matching output alone does not.

#### Violated contract or cost

B11–12 separates element count from child count and ordinary wrapping from output-conditioned aggregation. The comments misstate what regressions the fixtures can detect and what the benchmark exercises.

#### Root owner

The two integration input files and adversarial benchmark header above.

#### Suggested correction

Describe explicit forwarding, one grouped string, per-occurrence defaults in the loop and ordinary explicit nesting. Remove the unsupported claim that the literal tags prove output-conditioned selection.

#### Fix scope and preserved invariants

Comments only. Preserve executable inputs, case identities, outputs and benchmark workloads. Any stronger behavioural witness needs separate Tests review.

#### Required validation

Compare the comments to the two declaration/application pairs, both `expect.toml` files and the benchmark's actual nested call. Confirm no source expressions or expectations change.

#### Linked findings

None in the prior index. The adequacy of the empty-output oracle is a distinct Tests question.

### AUD-0194-F06: Changed Rust test modules lack their entry documentation

- State: `closed`
- Disposition: Candidate accepted at triage, fixed and verified independently. Document test boundaries and source publication after tokenisation.
- Kind: `Comments`
- Severity: Low

#### Evidence

The following 26 surviving changed files start at line 1 with imports, not module documentation. These are inherited omissions exposed by the cutover. Paths after the first two bullets are under `src/compiler_frontend/`.

- `crates/moth-mon/src/tests/reader_tests.rs`
- `src/build_system/tests/compile_project_frontend_tests/{entry_api_stability_tests,package_materialisation_tests}.rs`
- `ast/module_ast/finalization/tests/normalize_ast_{finalization,runtime,slot}_tests.rs`
- `ast/templates/styles/tests/code_tests.rs`, `ast/templates/tests/template_tests.rs`
- `ast/templates/tests/create_template_node/{mod,control_flow_tests,directive_style_tests,handler_runtime_tests,head_tests,parser_tir_tests,slot_constant_tests,template_head_tests,wrapper_tests}.rs`
- `ast/templates/tir/tests/{builder,ids,store,summary}_tests.rs`
- `compiler_messages/diagnostics/test_support.rs`, `headers/tests/parse_file_headers_{module_role,source_config}_tests.rs`, `style_directives/tests/style_directives_tests.rs`, `tokenizer/tests/lexer_tests.rs`

For example, `create_template_node/mod.rs:49-187,679-805` owns source publication, parser contexts, folding and the composed wrapper fixture shared with its child suites. `diagnostics/test_support.rs:24-52,120-156` bridges draft and compact diagnostic views, including deferred span covers. Neither entry tells a reader where those shared responsibilities live.

#### Counter-explanation tested

Individual test names and fixture comments help once the reader finds them. They do not map the shared setup or distinguish overlapping head, parser and TIR suites. The style rule expressly includes small handwritten files. Generated sources, existing file documentation or a test exemption would disprove applicability. These are handwritten Rust modules, not generated fixtures.

#### Violated contract or cost

The style guide requires a concise responsibility statement at each handwritten Rust entry. Without one, identifying the correct layer for a guard, span or handoff test requires inspecting helpers and child modules.

#### Root owner

The listed test modules and test support owners.

#### Suggested correction

Give each leaf a short responsibility statement. Map the shared fixture path and suite boundaries in `create_template_node/mod.rs`. Avoid repeating test names or listing every assertion.

#### Fix scope and preserved invariants

Opening documentation only in the listed files. Preserve test ownership, fixture setup, assertions and selection.

#### Required validation

Inspect the first documentation block of each listed file against its actual helpers or tests. Confirm the module map points to the shared setup and distinguishes source parsing from hand-built TIR.

#### Linked findings

None.

## Checked and clean

- `control_flow_suffix.rs` explains why `from` commits to the slot-loop grammar before the generic missing-body error. `core_directives.rs` distinguishes missing collection types from piped keys. `utilities/token_scan.rs` distinguishes static keys and type names from capacity dependencies.
- `pending_declarations.rs` explains why later receiver evidence can delay earlier diagnostics and why an operand must not suspend with a borrowed queue. `tir/preparation.rs:147-149,779-788,1010-1058` distinguishes published direct reads from ordinary loop work and explains validation before selection or payload loss.
- The runtime planner's guard-resolution block explains why presence is decided before copying. Its nested-plan leaf rule agrees with `tir/slot_plan.rs`. The handoff and HIR slot application headers explain why HIR consumes ordered captures without parsing the source again.
- `folded_template.rs` distinguishes local from portable leaves. The private-body fingerprint witness in `entry_api_stability_tests.rs` separates a semantic edit from moving the declaration. The literal before/after strings in `tir/tests/slot_composition_tests.rs:286-326` distinguish nesting order, not directives. `Style::suppress_child_templates` describes literal bracket parsing, not retired parent suppression.

## Limitations

Static Comments audit only. The baseline is supplied integration evidence, not checks rerun here. No builds, test runs or editor execution. Generated parser tables, generated documentation, canonical prose quality, behaviour, test sufficiency and unrelated pre-existing code are not assessed by this kind. No source comments or tests were changed.

## Resolution and verification

VerifyProseExit checked the references against adjacent readers, exact view transitions, fixtures and module entry points. The source-publication order in the test helper comment was corrected after review. Final integration: `c2e9ce55b8`. See the [completed audits log](../../completed_audits_log.md) for gate results and exclusions.
