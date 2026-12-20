# AUD-0213: MON cutover — Tests

- State: `closed`
- Kind: `Tests`
- Area: `contract.mon_cutover` - Phase 11 MON schema, prepared fields, record and variant defaults, bracket syntax, both writer paths, standalone API, re-export, examples, budget and source parity changes. Excludes unchanged scalar internals, Moth-native extraction and later naming work.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `ead2d112a6` against `ec61efb7f5`. `cargo test -p moth-mon` (56 unit, 60 public), `cargo test -p moth-lexical` (68), both `--doc` suites, `cargo test -p moth --test mon_reexport`, `cargo test -p moth --lib mon_syntax_parity` (33), `cargo clippy -p moth-mon --all-targets -- -D warnings` and `cargo check -p moth-mon --locked` passed. Nested defaults, payload defaults and runtime operand order passed via `target/debug/moth tests --case <id> --terse`. Docs check and release build passed (95 outputs).

## What was inspected

`crates/moth-mon/{Cargo.toml,README.md,src/{lib,model,reader,schema,writer,budget}.rs,src/tests/{reader,schema,uint,writer}_tests.rs,tests/public_api.rs,tests/public_api/{numeric,resources}.rs}`, `tests/mon_reexport.rs`, `src/lib.rs`, the changed `src/compiler_tests/mon_syntax_parity/` fixtures and their registration, support and source observation, plus the manifest, inputs and expectations for `custom_type_nested_defaults`, `custom_type_payload_field_defaults` and `runtime_named_constructor_operand_order`.

## Authorities read

Root rules, audit guide, Tests checklist, recording schema and style guide. Syntax Phase 11, Custom Types Task 6A/CT-12, bracket design §29, MON format and applicable language, compiler, testing and validation routes.

## Existing findings and active plans checked

Checked prior coverage, open findings and the bug queue against the active coordinated syntax and Custom Types handoff.

## Findings

### AUD-0213-F01: Test required parents with fully defaulted children

- State: `closed`
- Kind: `Tests`

**P2 · confidence 0.99 · `crates/moth-mon/tests/public_api.rs:1371–1379`**

The new required-field test omits a required scalar `host` inside `::selected()`, not a required parent whose entire child record can default. A codec that incorrectly derives an implicit parent default from its anonymous children would still pass. Existing optional-field and no-deep-merge tests exercise different rules; the source nested-default scenario deliberately permits derived defaults and cannot establish the host contract. CT-12 and MON’s schema rules explicitly distinguish these cases.

**Correction:** Extend the public API owner with required `layout` containing an anonymous field-only Custom Type whose height defaults to 720. Assert omission rejects with `MissingField` and the `layout` path on decode and programmatic document encoding, while `layout = ()` completes to height 720 and round-trips. Preserve explicit host default authority and source-only derivation. Validate with `cargo test -p moth-mon --test public_api`.

### AUD-0213-F02: Reject character collections as prepared text defaults

- State: `closed`
- Kind: `Tests`

**P2 · confidence 0.99 · `crates/moth-mon/tests/public_api.rs:1445–1448`**

The new text distinction test rejects authored character lists and empty brackets, but never supplies either as a `SchemaType::String` default. The parity fixtures also use the reader. A change accepting `Value::Collection` as text during `prepare_field`/`complete_value` would leave those assertions green. Existing invalid-default cases test numeric mismatches, maps and names, not this representation boundary. Phase 11.3 explicitly requires both field and default rejection.

**Correction:** Extend this public test or the schema preparation owner with empty and nonempty `Value::Collection` defaults under `String`, asserting `InvalidDefault`, the field path and no input span. Retain positive quoted strings and standalone `Collection<Char>` behavior. Validate with `cargo test -p moth-mon`.

### AUD-0213-F03: Exercise positional routing across the common/payload boundary

- State: `closed`
- Kind: `Tests`

**P2 · confidence 0.97 · `crates/moth-mon/src/tests/reader_tests.rs:1029–1037`**

The new combined receiver supplies only the first common field positionally and names `items`. The public anonymous case and crate example likewise supply one common argument, while parity’s positional `::Pair(1, 2)` has no common fields. A reader regression limiting positional arguments to the common prefix would pass all of those cases. Named lookup, default iteration and the source-only runtime operand-order scenario do not exercise this MON routing branch.

**Correction:** Extend the existing `Data` receiver with `event = ::Data(4, false, [8])`, asserting ordered `id`, `enabled`, `items` and defaulted `count`; add positional-plus-named duplicate supply of that first payload slot and assert `DuplicateArgument` with the payload path. Preserve common-first order and exact receiver types. Validate with `cargo test -p moth-mon custom_variants_complete_common_and_active_payload_fields`.

### AUD-0213-F04: Check default-expansion limits during typed variant encoding

- State: `closed`
- Kind: `Tests`

**P2 · confidence 0.98 · `crates/moth-mon/tests/public_api.rs:1333–1345`**

The new tight-budget case exercises only `decode_document`. No writer test exhausts `max_default_expansions`. The decoder charges independently in `reader::complete_fields`; encoding uses `schema::complete_record`. Removing the writer-side expansion charge for selected variant fields would leave the reader assertion and happy-path encoding green. Existing writer node, decoded-byte and output-budget tests constrain other counters, not this limit.

**Correction:** Reuse the tight receiver with an incomplete programmatic `Value::Choice` and assert `DefaultBudget`, the full variant/field path and no span on encoding; supply the field explicitly and assert successful output under the same limit. Include a payload omission at the boundary to protect the newly admitted payload-default path. Preserve independent resource counters and complete-result-only publication. Validate with `cargo test -p moth-mon --test public_api`.

## Checked and clean

Public/standalone type identity and executable example; prepared schema collisions and invalid payload defaults; ordered common/payload completion, contextual anonymous variants, explicit `none`, qualification and total-field parentheses; exact scalar and map-key assertions, decoded duplicate keys, bracket kind separation and old-brace rejection; writer declaration order, output limits and pretty/compact comparison; independent real-source typed observations and diagnostic comparisons; intentional Unicode gap. Selected HTML cases have rendered-output assertions and separate primary contracts.

## Limitations

Static inspection of changed handoffs using the baseline checks above. No independent build, measurement or claims about excluded areas.

## Resolution and verification

Accepted after triage and corrected at `ad85886e67`. Added host-required parent and text-default rejection, positional common-to-payload routing with duplicate detection, and encoder expansion controls for both groups.

VerifyMonCodec and VerifyMonTests independently retraced the corrected paths. `cargo test -p moth-mon` (56 unit, 63 public), `cargo test -p moth-lexical` (68), both `--doc` suites, `cargo test -p moth --test mon_reexport`, `cargo test -p moth --lib mon_syntax_parity` (33), `cargo clippy -p moth-mon --all-targets -- -D warnings` passed. Nested defaults, payload defaults and runtime operand order passed via `target/debug/moth tests --case <id> --terse`. Docs check and release build passed (95 outputs). `just validate` passed 10,351 Rust and 4,452 project outcomes. `just test-honesty-audit`: 337 advisory findings, no hard or integrity findings.
