# AUD-0210: MON cutover — Diagnostics

- State: `closed`
- Kind: `Diagnostics`
- Area: `contract.mon_cutover` - Phase 11 MON schema, prepared fields, record and variant defaults, bracket syntax, both writer paths, standalone API, re-export, examples, budget and source parity changes. Excludes unchanged scalar internals, Moth-native extraction and later naming work.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `ead2d112a6` against `ec61efb7f5`. `cargo test -p moth-mon` (56 unit, 60 public), `cargo test -p moth-lexical` (68), both `--doc` suites, `cargo test -p moth --test mon_reexport`, `cargo test -p moth --lib mon_syntax_parity` (33), `cargo clippy -p moth-mon --all-targets -- -D warnings` and `cargo check -p moth-mon --locked` passed. Nested defaults, payload defaults and runtime operand order passed via `target/debug/moth tests --case <id> --terse`. Docs check and release build passed (95 outputs).

## What was inspected

`crates/moth-mon/src/{lib,model,reader,schema,writer,error,budget}.rs`, crate README, affected codec unit/public tests, `src/lib.rs`, `tests/mon_reexport.rs`, changed `mon_syntax_parity` fixtures and their observation and rejection dispatch.

## Authorities read

Root rules, audit guide, Diagnostics checklist, recording schema and style guide. Syntax Phase 11, Custom Types Task 6A/CT-12, bracket design §29, MON format and applicable language, compiler, testing and validation routes.

## Existing findings and active plans checked

Checked prior coverage, open findings and the bug queue against the active coordinated syntax and Custom Types handoff.

## Findings

### AUD-0210-F01: Distinguish anonymous and named qualifier failures in typed encoding

- State: `closed`
- Kind: `Diagnostics`

**P2 · Confidence 0.98 · `crates/moth-mon/src/schema.rs:857–864`**

`complete_value` now replaces the expected nominal name with a generic explanation shared by two materially different failures. With a `Theme` receiver declaring `Light`, `encode_value` on a `Value::Choice` qualified `Other` produces `QualifierMismatch at $: qualifier 'Other' does not match the receiving Custom Type`. An anonymous receiver produces the identical detail, although no replacement qualifier is legal there. Both have no span or related labels. The same loss reaches `encode_document` and default preparation through `value_error`, which projects the latter to `InvalidDefault`.

**Counter-explanation:** Avoiding a synthetic anonymous name is correct, but does not require dropping the known name for named receivers or concealing that anonymous receivers forbid qualification. The previous named diagnostic included the expected name, and `reader.rs:1853–1865` already distinguishes these cases. The opaque prepared schema and error renderer cannot recover the lost distinction.

**Correction:** At the existing qualifier comparison, branch on the optional receiving name. Report the expected name for named receivers and explicitly require an unqualified contextual variant for anonymous receivers. Preserve rejection, codes, paths, absence of fabricated spans, budget checks and default projection.

**Validation:** Extend existing qualifier cases in `writer_tests.rs` and `tests/public_api/resources.rs` to assert the distinct relevant details for supplied values and defaults, with matching named and unqualified anonymous controls. Run focused `cargo test -p moth-mon` coverage.

## Checked and clean

Structured first-error propagation remains separate from compiler diagnostics. Bracket delimiter messages, duplicate decoded-key locations, common/payload collision paths, required-field and argument codes, invalid-default projection and omitted-default budget paths are preserved. Both writer entry points validate before publishing output. The re-export retains identical types. Parity rejection dispatch compares independent codes, spans and paths.

## Limitations

Static inspection of changed handoffs using the baseline checks above. No independent build, measurement or claims about excluded areas.

## Resolution and verification

Accepted after triage and corrected at `ad85886e67`. Named receivers report the expected name. Anonymous receivers explain that the qualifier must be omitted. The same distinction survives default validation.

VerifyMonCodec and VerifyMonTests independently retraced the corrected paths. `cargo test -p moth-mon` (56 unit, 63 public), `cargo test -p moth-lexical` (68), both `--doc` suites, `cargo test -p moth --test mon_reexport`, `cargo test -p moth --lib mon_syntax_parity` (33), `cargo clippy -p moth-mon --all-targets -- -D warnings` passed. Nested defaults, payload defaults and runtime operand order passed via `target/debug/moth tests --case <id> --terse`. Docs check and release build passed (95 outputs). `just validate` passed 10,351 Rust and 4,452 project outcomes. `just test-honesty-audit`: 337 advisory findings, no hard or integrity findings.
