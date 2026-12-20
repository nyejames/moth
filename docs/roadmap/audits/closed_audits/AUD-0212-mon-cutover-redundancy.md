# AUD-0212: MON cutover — Redundancy

- State: `closed`
- Kind: `Redundancy`
- Area: `contract.mon_cutover` - Phase 11 MON schema, prepared fields, record and variant defaults, bracket syntax, both writer paths, standalone API, re-export, examples, budget and source parity changes. Excludes unchanged scalar internals, Moth-native extraction and later naming work.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `ead2d112a6` against `ec61efb7f5`. `cargo test -p moth-mon` (56 unit, 60 public), `cargo test -p moth-lexical` (68), both `--doc` suites, `cargo test -p moth --test mon_reexport`, `cargo test -p moth --lib mon_syntax_parity` (33), `cargo clippy -p moth-mon --all-targets -- -D warnings` and `cargo check -p moth-mon --locked` passed. Nested defaults, payload defaults and runtime operand order passed via `target/debug/moth tests --case <id> --terse`. Docs check and release build passed (95 outputs).

## What was inspected

the integrated production and test diff, MON model, preparation, reader, completion, writer, budget and error owners, public API, examples, re-export and parity fixture/observation consumers.

## Authorities read

Root rules, audit guide, Redundancy checklist, recording schema and style guide. Syntax Phase 11, Custom Types Task 6A/CT-12, bracket design §29, MON format and applicable language, compiler, testing and validation routes.

## Existing findings and active plans checked

Checked prior coverage, open findings and the bug queue against the active coordinated syntax and Custom Types handoff.

## Findings

### AUD-0212-F01: Share bracket literals between parity fixture inputs

- State: `closed`
- Kind: `Redundancy`

`src/compiler_tests/mon_syntax_parity/collections.rs:84–88`, also 78, 109–111, 130–131, 155–156, 237–240 and `reserved_names.rs:309–335`. The delimiter cutover makes previously different MON and source spellings identical, but the fixtures still author each separately. For example, the escaped duplicate-key map is formatted twice independently. `support.rs::assert_fixture` uses the source override instead of the MON literal and compares outcomes, not input spelling. Changing one spelling to a decoded-equivalent form can therefore leave the test green without exercising identical syntax. Independent parsers and expected outcomes are necessary; independently maintained copies of the same input are not. The existing `map_source` accepts a borrowed literal, and `perturbations.rs::map_spacing_fixture` already uses one literal for both envelopes. Reuse each literal in the source override, retaining typed source wrappers, independent reasons, spans, values and intentional differences. Validate with `cargo test -p moth --lib mon_syntax_parity`. No existing tracker found for this root.

## Checked and clean

Common fields are stored once; the selected borrowed view serves lookup and declaration order without per-variant copies. The former nominal schema variants, default-policy flag and separate choice routing/rendering loops are removed. Both encoders use one renderer. Separate literal and programmatic validation remain justified by spans, value ownership and failure ordering. Data-record framing, standalone character sequences, private pretty rendering and the direct facade re-export have distinct supported contracts.

## Limitations

Static inspection of changed handoffs using the baseline checks above. No independent build, measurement or claims about excluded areas.

## Resolution and verification

Accepted after triage and corrected at `ad85886e67`. The source wrapper and MON fixture now share each literal, including escaped duplicate keys. Typed receiver envelopes and error expectations remain independent.

VerifyMonCodec and VerifyMonTests independently retraced the corrected paths. `cargo test -p moth-mon` (56 unit, 63 public), `cargo test -p moth-lexical` (68), both `--doc` suites, `cargo test -p moth --test mon_reexport`, `cargo test -p moth --lib mon_syntax_parity` (33), `cargo clippy -p moth-mon --all-targets -- -D warnings` passed. Nested defaults, payload defaults and runtime operand order passed via `target/debug/moth tests --case <id> --terse`. Docs check and release build passed (95 outputs). `just validate` passed 10,351 Rust and 4,452 project outcomes. `just test-honesty-audit`: 337 advisory findings, no hard or integrity findings.
