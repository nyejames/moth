# AUD-0227: Syntax corpus — Tests

- State: `closed`
- Kind: `Tests`
- Area: `contract.syntax_corpus` - Phase 13 source and codec retirement, executable examples, benchmark root, empty receiver and capacity cases, template and text output, progress and corpus ledger.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `0424424527` against `a590972a75`. `just validate` passed 10,366 Rust and 4,452 project outcomes plus docs. `just test-honesty-audit`: 337 advisory, no hard or integrity findings. `just bench-validate` passed 152 cases. Docs built 95 files with 5,612 internal links resolved.

## What was inspected

AUD-0227 — Tests, `contract.syntax_corpus`, `a590972a75..0424424527`. Reviewed the changed Rust and integration tests, benchmark root, progress updates and corpus ledger against Phase 13, S10, B25/B33, the testing and validation authorities, canonical language references and audit checklist. Traced diagnostic helpers, MON parity comparison, manifest selection and HTML/HTML-Wasm rendered-output dispatch. Compared affected activation expectations and supplied CLI inventory. Read-only review; validation evidence supplied by parent, no independent runs.

## Authorities read

Root rules, audit guide, Tests checklist, recording schema and style guide. S10, B25/B33, the syntax corpus ledger and applicable compiler and codec contracts. The review compared the active manifest and activation expectations.

## Existing findings and active plans checked

Checked prior coverage, open findings and the bug queue against the active coordinated syntax and Custom Types handoff.

## Findings

### AUD-0227-F01: Protect literal braces inside quoted MON data

- State: `closed`
- Kind: `Tests`

**Priority:** P2. **Confidence:** 0.95.

**Evidence:** `crates/moth-mon/src/tests/reader_tests.rs:451–459` rejects retired list and map openers, but supplies no quoted positive counterpart. B33 gate E explicitly requires quoted braces. The existing parity fixture `common_quoted_escapes_unicode_and_delimiter_text` in `src/compiler_tests/mon_syntax_parity/strings.rs` checks `// -- ) , =`, not braces. The standalone reader, writer and public API tests likewise lack literal brace payloads.

**Counterargument tested:** Unicode escape coverage includes braces, but `reader.rs:908–947` dispatches escapes separately from ordinary quoted characters. Rejecting or rewriting literal braces inside strings could therefore pass the existing suite. An independently asserted literal-brace round trip would disprove the gap.

**Remedy and witness:** Extend the existing quoted-delimiter parity fixture and standalone round-trip owner with literal text such as `"{1, 2}"` and a quoted brace-form map containing escaped quotes. Assert exact decoded text and round-trip identity, retaining the unquoted opener failures and their spans. No grammar or compatibility change.

**Required validation:** Run the affected `moth-mon` reader/writer tests and `cargo test -p moth --lib mon_syntax_parity`.

## Checked and clean

The new retirement cases distinguish authored rejection sites from valid neighbouring constructs. Capacity tests retain exact, overflowing and unknown-bound distinctions. Empty-body cases exercise six receiving contexts. Both expanded integration scenarios retain their previous exact outputs and add observable assertions on both backends. MON parity checks independently expected typed values. The benchmark is not counted as correctness coverage. Deferred generics, closures, channels and region execution remain outside scope. **Complete for changed handoffs; one finding.**

## Limitations

Static inspection of changed handoffs using the baseline checks above. No independent build, measurement or claims about excluded areas.

## Resolution and verification

Accepted after triage and corrected at `6d8a7123bf`. Quoted list and map braces survive source and codec comparisons and exact writer round trips. Unquoted braces still fail at the opener.

`cargo fmt --all --check`, the two codec tests by name, `cargo test -p moth --lib mon_syntax_parity` (33), the three affected HTML development cases and `just ci-gate-docs` passed.
