# AUD-0214: MON cutover — Style

- State: `closed`
- Kind: `Style`
- Area: `contract.mon_cutover` - Phase 11 MON schema, prepared fields, record and variant defaults, bracket syntax, both writer paths, standalone API, re-export, examples, budget and source parity changes. Excludes unchanged scalar internals, Moth-native extraction and later naming work.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `ead2d112a6` against `ec61efb7f5`. `cargo test -p moth-mon` (56 unit, 60 public), `cargo test -p moth-lexical` (68), both `--doc` suites, `cargo test -p moth --test mon_reexport`, `cargo test -p moth --lib mon_syntax_parity` (33), `cargo clippy -p moth-mon --all-targets -- -D warnings` and `cargo check -p moth-mon --locked` passed. Nested defaults, payload defaults and runtime operand order passed via `target/debug/moth tests --case <id> --terse`. Docs check and release build passed (95 outputs).

## What was inspected

`ec61efb7f5..ead2d112a6`, including the standalone manifest, README, `lib.rs`, `model.rs`, `schema.rs`, `reader.rs`, `writer.rs`, codec-local and public test changes, `tests/mon_reexport.rs` and all changed MON parity families. Traced adjacent budget/error owners, compiler re-export, parity fixture dispatch and typed observations.

## Authorities read

Root rules, audit guide, Style checklist, recording schema and style guide. Syntax Phase 11, Custom Types Task 6A/CT-12, bracket design §29, MON format and applicable language, compiler, testing and validation routes.

## Existing findings and active plans checked

Checked prior coverage, open findings and the bug queue against the active coordinated syntax and Custom Types handoff.

## Findings

### AUD-0214-F01: Make constructor field-path restoration explicit

- State: `closed`
- Kind: `Style`

P3, confidence 0.94. `crates/moth-mon/src/reader.rs:1618–1627` (also 1691–1700 and 1719–1731).

`complete_fields`, called by both record and variant validation, now balances a field push and optional variant push through separate unconditional and conditional `pop()` calls in positional, named and omitted-default branches. A maintainer must reconstruct the number of pushed segments independently at each exit to verify that a sibling field cannot inherit the preceding variant path. This is particularly difficult because supplied and defaulted branches charge their names at different points.

**Counter-explanation:** Explicit pops avoid a guard abstraction and currently balance correctly. However, nearby `validate_map`, `parse_argument` and `parse_optional_payload` already demonstrate a simpler local convention: save the incoming path length and truncate to that checkpoint after successful child processing. This requires no new abstraction or change in charging order.

**Correction:** In the reader’s shared completion loop, capture the parent path length and restore it with `truncate` after each successful child validation or default copy. Preserve the current error propagation, exact byte spans, first-error ordering, decoded-byte/default charges and variant-plus-field paths. Do not move charges across path pushes or merge the independent schema-validation owner.

**Validation:** Focused reader and public API tests covering mixed positional/named fields, missing and duplicate arguments, nested defaults and budget failures; source parity and `moth-mon` clippy.

## Checked and clean

The borrowed `FieldView` makes common-before-payload lookup and ordering explicit without copying declarations. Record-root checks, variant selection, schema collision handling and iterative rejection cleanup retain identifiable owners. The writer delegates merged field rendering to `write_record` while retaining distinct map/sequence operations. Public examples and re-export use the current schema directly. Both source observation paths classify text by receiver identity rather than inspecting collection contents.

## Limitations

Static inspection of changed handoffs using the baseline checks above. No independent build, measurement or claims about excluded areas.

## Resolution and verification

Accepted after triage and corrected at `ad85886e67`. Restore supplied-field paths to a saved parent length. Default completion moves owned field and variant names back into the output. Supplied output-label exhaustion stays at the parent constructor.

VerifyMonCodec and VerifyMonTests independently retraced the corrected paths. `cargo test -p moth-mon` (56 unit, 63 public), `cargo test -p moth-lexical` (68), both `--doc` suites, `cargo test -p moth --test mon_reexport`, `cargo test -p moth --lib mon_syntax_parity` (33), `cargo clippy -p moth-mon --all-targets -- -D warnings` passed. Nested defaults, payload defaults and runtime operand order passed via `target/debug/moth tests --case <id> --terse`. Docs check and release build passed (95 outputs). `just validate` passed 10,351 Rust and 4,452 project outcomes. `just test-honesty-audit`: 337 advisory findings, no hard or integrity findings.
