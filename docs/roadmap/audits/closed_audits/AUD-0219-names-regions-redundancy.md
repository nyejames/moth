# AUD-0219: Naming and regions — Redundancy

- State: `closed`
- Kind: `Redundancy`
- Area: `contract.naming_regions_entry` - Phase 12 classified naming and aliases, lexical inventory and Math, JS annotations, source-directive attachment, region refusals, runtime entry fragments and migrated callers.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `16b23cbd97` against `267b4f6d75`. `just validate` passed (10,359 Rust tests, 4,452 project checks, docs). 375 focused Rust checks and `target/debug/moth tests --case generic_fn_imported_generic_body_call_success --terse` passed. MON and lexical doc suites and 33 syntax parity tests passed.

## What was inspected

Complete Redundancy coverage of `contract.naming_regions_entry` for `267b4f6d75..16b23cbd97`. Traced `symbols/identifier_policy.rs`, declaration and capture parsers, `headers/binding_environment/`, shared lexical inventory and highlighting, Core Math, JS annotation extraction and diagnostic conversion, `style_directives/`, header preparation, token reference scanning, statement dispatch, entry HIR lowering and affected preparation tests.

## Authorities read

Root rules, audit guide, Redundancy checklist, recording schema and style guide. Phase 12, canonical naming, directive, constraint, declared-region and entry-fragment contracts, compiler/build ownership, JS annotation and MON lexical rules. Region activation and Phase 13 learning-page reconciliation excluded.

## Existing findings and active plans checked

Checked prior coverage, open findings and the bug queue against the active coordinated syntax and Custom Types handoff.

## Findings

### AUD-0219-F01: Retain prepared entry directive attachments instead of recapturing them

- State: `closed`
- Kind: `Redundancy`

**Evidence and priority:** P2. `src/compiler_frontend/headers/file_parser.rs:541-556,649-658` resolves and validates the directive run, but passes only its starting token index to `handle_runtime_bracket_fragment`. `record_pending_run_for_statement` similarly discards parsed annotations. `headers/file_state.rs:247-264` publishes a token sequence with an empty directive list. `style_directives/source.rs:688-705,853-1008` then looks up the same directives and recaptures operands, duplicates, separators and line boundaries. The new `RegionLabel` remapping in `headers/types.rs:1232-1236` and rebinding in `style_directives/source.rs:123-127` cannot receive a published region annotation: `header_accepts_source_directive` rejects it, and executable runs retain only tokens.

**Witness:** In `@entry.moth`, `$todo "note"` followed by `$runtime` and then `[3]` goes through both captures. `$region scratch` followed by `{ value = 1 }` similarly loses the prepared label before AST reconstructs it.

**Counter-explanation tested:** Header partitioning and AST semantic validation genuinely differ. That does not require repeating syntax capture for the same direct entry run. Nested body runs have no prepared annotation and still require AST capture. A published executable attachment consumed by AST would disprove the finding; the start-header constructor and dispatch show none.

**Root and remedy:** The entry preparation handoff discards its typed facts. Retain prepared runs keyed to their immediate start-body targets, remap and rebind them through their actual owner, and let AST consume them for folding, eligibility and role application. Remove displaced recapture and unreachable declaration-header remapping. Preserve segmented source order, exact spans, suspended operand resumption, duplicate precedence, numeric reach and deferred region refusal. Validate entry-fragment, source-directive, region, non-identity remap/rebind and mixed-order integration cases.

### AUD-0219-F02: Remove the orphaned per-file preparation warning pipeline

- State: `closed`
- Kind: `Redundancy`

**Evidence and priority:** P2. `src/compiler_frontend/headers/file_parser.rs:845-850,1065-1070` removes the last header warning sink. `headers/file_state.rs:37,72,230,286-292` still constructs and transports an always-empty bag through success and rejection. `headers/parse_file_headers.rs:216-231`, `headers/types.rs:1886,2063,2196,2955` and `src/build_system/create_project_modules/module_preparation.rs:943-971,1308-1321,1459-1478` still validate, remap, detach and aggregate it. The changed `src/build_system/tests/module_preparation_tests.rs:2413-2420,2494-2506` explicitly acknowledges the missing producer and injects CSS warnings into preparation state and completed chunks.

**Witness:** `Beta #= 2` now rejects with a naming error; `beta #= 2` produces no preparation warning. Tokenization failures, `.mtf`, Markdown and discovery failure constructors also supply empty bags. Only test injection exercises nonempty per-file warning transport.

**Counter-explanation tested:** Deterministic warning publication remains necessary for real AST and later-stage warnings. CSS diagnostics originate later and do not establish a preparation producer. A supported source adapter or parser emitting a preparation warning would disprove this finding; none was found.

**Root and remedy:** The hard-error migration removed the producers without retiring their dedicated transport. Delete the empty per-file warning state and its preparation-only merge/remap plumbing, including synthetic tests that require that state. Preserve real warning publication, ordered diagnosed failures, source/path/string identity and infrastructure separation. Validate serial, chunked and indexed preparation, facade adoption, preparation failure remapping and real later-stage warning publication.

## Checked and clean

The shared lexical inventory now owns `into`; channel highlighting and executable `type` remain deliberate distinctions. Classified naming and JS annotations share the category predicates without imposing casing on MON. Source, provider and external aliases resolve through different identity domains, justifying separate category projections. Math keeps one lowercase source inventory and unchanged F64 host values. The old identifier-colon region dispatcher, alias warnings, generic casing helper and tilde runtime-fragment classification are gone. Region labels stay outside expression folding and inherited constraints. Runtime fragments reach `PushStartRuntimeFragment` and its existing HIR accumulator. **Result: findings.**

## Limitations

Static inspection of changed handoffs using the baseline checks above. No independent build, measurement or claims about excluded areas.

## Resolution and verification

Accepted after triage and corrected at `c40c09102e`. The entry cursor consumes prepared annotations. Preparation no longer transports a never-produced warning bag; AST warnings move directly to their consumers.

`cargo test -p moth --lib` with affected filters passed 1,375 tests. `just validate` passed 10,361 Rust and 4,452 project outcomes plus docs. `just test-honesty-audit` reported no open hard or integrity findings. `moth build docs --release` produced 95 files; the rendered progress row names `$runtime`.
