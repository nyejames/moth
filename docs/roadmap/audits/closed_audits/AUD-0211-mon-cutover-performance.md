# AUD-0211: MON cutover — Performance

- State: `closed`
- Kind: `Performance`
- Area: `contract.mon_cutover` - Phase 11 MON schema, prepared fields, record and variant defaults, bracket syntax, both writer paths, standalone API, re-export, examples, budget and source parity changes. Excludes unchanged scalar internals, Moth-native extraction and later naming work.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `ead2d112a6` against `ec61efb7f5`. `cargo test -p moth-mon` (56 unit, 60 public), `cargo test -p moth-lexical` (68), both `--doc` suites, `cargo test -p moth --test mon_reexport`, `cargo test -p moth --lib mon_syntax_parity` (33), `cargo clippy -p moth-mon --all-targets -- -D warnings` and `cargo check -p moth-mon --locked` passed. Nested defaults, payload defaults and runtime operand order passed via `target/debug/moth tests --case <id> --terse`. Docs check and release build passed (95 outputs).

## What was inspected

`crates/moth-mon/src/{lib,model,schema,reader,writer,budget,error}.rs`, changed codec unit/public tests, README and version metadata, `src/lib.rs`, `tests/mon_reexport.rs`, changed `mon_syntax_parity` fixtures, observation and assertion paths.

## Authorities read

Root rules, audit guide, Performance checklist, recording schema and style guide. Syntax Phase 11, Custom Types Task 6A/CT-12, bracket design §29, MON format and applicable language, compiler, testing and validation routes.

## Existing findings and active plans checked

Checked prior coverage, open findings and the bug queue against the active coordinated syntax and Custom Types handoff.

## Findings

### AUD-0211-F01: Reuse the owned variant name when completing omitted fields

- State: `closed`
- Kind: `Performance`

P2 · Structural efficiency, unmeasured · Confidence 0.98  
`crates/moth-mon/src/reader.rs:1719–1728`, `complete_fields`

The new omission branch charges and allocates `variant.name.to_owned()` for every defaulted common or payload field, then immediately drops that path segment. The same function has already charged and retained the variant string in `owned_header`. A valid 4,096-byte variant name with 4,096 distinct defaulted Boolean fields and no supplied arguments requests 16 MiB in variant-path copies alone, exhausting the default decoded-byte budget once the header and labels are included. The schema and input individually fit the ordinary limits.

**Counter-explanation:** Owned error paths and pre-allocation accounting are mandatory, but independent variant strings per omitted field are not. `clone_default` borrows the path, and `MonError` owns its failure snapshot. Successful completion can recover the existing string, as programmatic completion already does. The earlier reader charged supplied arguments similarly, but this finding concerns only the newly introduced default expansion branch.

**Correction:** Move the already-charged header string into the variant path for default completion and recover it for the returned choice. Avoid repeated variant copies and their associated charges. Preserve independent output ownership, exact field and variant paths, spans, declaration order, first-error behaviour and charges for actual field/default allocations.

**Validation:** Add a focused public decode witness with multiple omitted common and payload fields, a long variant name and a constrained decoded-byte limit. Retain default-expansion exhaustion and nested failure-path assertions. Run the codec tests and affected parity tests. No speedup or allocator-memory savings claimed.

## Checked and clean

Common declarations and sorted lookup indexes are retained once; borrowed `FieldView` selects common and active payload fields without materialising a merged collection. Collision checks reuse the common lookup. Both encoders share completion and rendering, including the corrected programmatic variant-name reuse. Bracket dispatch retains separate map and collection paths. Prepared defaults are copied through bounded traversal without rebuilding map indexes. The facade is a direct re-export.

## Limitations

Static inspection of changed handoffs using the baseline checks above. No independent build, measurement or claims about excluded areas.

## Resolution and verification

Accepted after triage and corrected at `ad85886e67`. Move the charged variant name into the completion path and recover it for the result. The long-name case completes both omitted groups within 600 decoded bytes. No timing claim.

VerifyMonCodec and VerifyMonTests independently retraced the corrected paths. `cargo test -p moth-mon` (56 unit, 63 public), `cargo test -p moth-lexical` (68), both `--doc` suites, `cargo test -p moth --test mon_reexport`, `cargo test -p moth --lib mon_syntax_parity` (33), `cargo clippy -p moth-mon --all-targets -- -D warnings` passed. Nested defaults, payload defaults and runtime operand order passed via `target/debug/moth tests --case <id> --terse`. Docs check and release build passed (95 outputs). `just validate` passed 10,351 Rust and 4,452 project outcomes. `just test-honesty-audit`: 337 advisory findings, no hard or integrity findings.
