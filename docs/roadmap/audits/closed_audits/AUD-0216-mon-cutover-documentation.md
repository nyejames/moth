# AUD-0216: MON cutover — Documentation

- State: `closed`
- Kind: `Documentation`
- Area: `contract.mon_cutover` - Phase 11 MON schema, prepared fields, record and variant defaults, bracket syntax, both writer paths, standalone API, re-export, examples, budget and source parity changes. Excludes unchanged scalar internals, Moth-native extraction and later naming work.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `ead2d112a6` against `ec61efb7f5`. `cargo test -p moth-mon` (56 unit, 60 public), `cargo test -p moth-lexical` (68), both `--doc` suites, `cargo test -p moth --test mon_reexport`, `cargo test -p moth --lib mon_syntax_parity` (33), `cargo clippy -p moth-mon --all-targets -- -D warnings` and `cargo check -p moth-mon --locked` passed. Nested defaults, payload defaults and runtime operand order passed via `target/debug/moth tests --case <id> --terse`. Docs check and release build passed (95 outputs).

## What was inspected

`crates/moth-mon/{Cargo.toml,README.md,src/{lib,model,schema,reader,writer}.rs}`, public API/resource tests, reader/writer assertions, `src/lib.rs`, `tests/mon_reexport.rs`, source-parity choices, defaults, strings, gaps and observation dispatch, `index.md`, Progress and generated Progress/MON pages.

## Authorities read

Root rules, audit guide, Documentation checklist, recording schema and style guide. Syntax Phase 11, Custom Types Task 6A/CT-12, bracket design §29, MON format and applicable language, compiler, testing and validation routes.

## Existing findings and active plans checked

Checked prior coverage, open findings and the bug queue against the active coordinated syntax and Custom Types handoff.

## Findings

No findings.

## Checked and clean

- The executable `::Resized(800)` example correctly receives common width and defaulted payload height 720. The public schema, prepared field view, reader and both encoders agree on completion and ordering.
- README migration instructions and version `0.2.0` distinguish bracket containers, empty text and application-owned versioning without promising legacy syntax acceptance.
- Anonymous qualifiers, explicit `none`, required fields, bounded defaults and document versus nested-value framing agree with the public examples and implementation.
- Rendered Progress links to MON and distinguishes delivered Rust codec features from deferred native integration. Parity fixtures retain the Unicode escape gap and intentional text/source differences. The index routes to the correct owners.
- No obsolete `SchemaType::Struct` or `SchemaType::Choice` claims found in the inspected current documentation.

## Limitations

Static inspection of changed handoffs using the baseline checks above. No independent build, measurement or claims about excluded areas.
