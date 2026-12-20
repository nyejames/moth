# AUD-0215: MON cutover — Comments

- State: `closed`
- Kind: `Comments`
- Area: `contract.mon_cutover` - Phase 11 MON schema, prepared fields, record and variant defaults, bracket syntax, both writer paths, standalone API, re-export, examples, budget and source parity changes. Excludes unchanged scalar internals, Moth-native extraction and later naming work.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `ead2d112a6` against `ec61efb7f5`. `cargo test -p moth-mon` (56 unit, 60 public), `cargo test -p moth-lexical` (68), both `--doc` suites, `cargo test -p moth --test mon_reexport`, `cargo test -p moth --lib mon_syntax_parity` (33), `cargo clippy -p moth-mon --all-targets -- -D warnings` and `cargo check -p moth-mon --locked` passed. Nested defaults, payload defaults and runtime operand order passed via `target/debug/moth tests --case <id> --terse`. Docs check and release build passed (95 outputs).

## What was inspected

`crates/moth-mon/src/{lib,model,schema,reader,writer}.rs`, changed codec unit and public API tests, README examples, `tests/mon_reexport.rs`, changed `src/compiler_tests/mon_syntax_parity/` families and adjacent fixture, observation and gap owners.

## Authorities read

Root rules, audit guide, Comments checklist, recording schema and style guide. Syntax Phase 11, Custom Types Task 6A/CT-12, bracket design §29, MON format and applicable language, compiler, testing and validation routes.

## Existing findings and active plans checked

Checked prior coverage, open findings and the bug queue against the active coordinated syntax and Custom Types handoff.

## Findings

### AUD-0215-F01: Explain the semantic meaning of an empty selected payload

- State: `closed`
- Kind: `Comments`

P3 · Confidence 0.97 · `crates/moth-mon/src/schema.rs:126–131`

`FieldView` documents borrowing without duplication but omits that `Some(empty)` and `None` have different diagnostic semantics. The patch removes `RecordContext` and makes `complete_record` derive variant context from `fields.payload.is_some()` at lines 954, 971 and 998. For a `Variant::unit("Ready")` with required common fields, an omitted common field must produce `Arity`, not `MissingField`; unknown and duplicate names likewise use argument diagnostics. Treating an empty payload as absent would silently change these results while preserving field iteration and lookup.

The strongest counter-explanation is that the distinction follows from `with_payload` and field ordering. Neither explains why an empty group must remain present, and the relevant diagnostic decisions are hundreds of lines away. The root owner is `FieldView`. Add a short declaration comment identifying `Some` as selected-variant context even with zero payload fields, and `None` as record context. Preserve the borrowed representation, ordering, defaults and diagnostic codes. Verify against both constructors and the three completion branches; no behaviour change or new tests required.

## Checked and clean

Public and prepared Custom Type comments reflect common-field ordering, anonymous qualification and payload defaults. Reader and writer headers accurately describe separate parsing, validation and rendering ownership. Budget and iterative cleanup explanations agree with their enforcement. The revised schema-name budget example correctly counts shared declarations once. Parity fixtures distinguish source identity, MON literal data and remaining Unicode support gaps.

## Limitations

Static inspection of changed handoffs using the baseline checks above. No independent build, measurement or claims about excluded areas.

## Resolution and verification

Accepted after triage and corrected at `ad85886e67`. FieldView documents why an empty payload still selects argument diagnostics.

VerifyMonCodec and VerifyMonTests independently retraced the corrected paths. `cargo test -p moth-mon` (56 unit, 63 public), `cargo test -p moth-lexical` (68), both `--doc` suites, `cargo test -p moth --test mon_reexport`, `cargo test -p moth --lib mon_syntax_parity` (33), `cargo clippy -p moth-mon --all-targets -- -D warnings` passed. Nested defaults, payload defaults and runtime operand order passed via `target/debug/moth tests --case <id> --terse`. Docs check and release build passed (95 outputs). `just validate` passed 10,351 Rust and 4,452 project outcomes. `just test-honesty-audit`: 337 advisory findings, no hard or integrity findings.
