# AUD-0145: Template boundaries - diagnostics

- State: `complete`
- Kind: `Diagnostics`
- Area: `frontend.ast.required_template_calls` - structural capacity, call publication and loop capture and immediate consumers (Phase 5 exit delta)
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `d7d3b8b9d7..aa633530c6` on `feature/wiring-official-handoff`. Gate 5: 2,538 scoped Rust tests passed, 1,101 distinct CLI controls (488 successes, 613 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy`, docs check and release build (95 files). No integrated qualification or throughput claim.

## What was inspected

Changed Rust paths under `src/compiler_frontend/ast/`: `templates/tir/capacity_proof.rs`, `templates/tir/mod.rs`, `numeric_construction.rs`, `templates/create_template_node.rs`, `statements/numeric_body_completion.rs`, `const_values/binding.rs`, `const_values/const_execution/rewrite.rs`, `templates/tests/ordered_construction_tests.rs`, `templates/template_body_parser.rs`, `templates/template_control_flow/mod.rs`, `templates/template_control_flow/validation.rs`, `templates/tir/expression_overlays.rs`, `templates/tir/fold/control_flow.rs`, `templates/tir/preparation.rs`.

Also `tests/cases/template_loop_head_source_capture/{input/@entry.moth,expect.toml}` and all 11 changed documentation paths. Adjacent source: `src/compiler_frontend/ast/{fixed_capacity,expressions/{expression_store,function_calls},statements/declarations,templates/{error,template_folding,tir/{view,fold/reducer}}}.rs`; `src/compiler_frontend/compiler_messages/{diagnostics/{reason_keys,reasons,families/{calls_data,choices_control_flow}},render/{mod,templates}}.rs`.

## Authorities read

`AGENTS.md`, audit guide, Diagnostics checklist and recording instructions. Authorities: AGENTS, code-review skill, audit guide/kind index/Diagnostics/report instructions; audit log, open findings, reservation, bug queue, roadmap, prior AUD-0124/0131/0138 and accepted 0140/0142/0144; syntax Phase 5 and exit rules, post-syntax Tasks 1–2; compiler overview/invariants, diagnostics and Stage 4, data-layout spans/schema, build invariants/budgets, B11/B19–26, S10, progress, language overview, cheatsheet, canonical template/constant/call/default/loop/fixed-collection clauses and style/testing/validation routes. Reviewed packet, ledger, commands, corrected review, both `verification-Validate{Guard,Head}58.md` reports; relevant rows of `{result,extra,qa,head,guard,presence,static,kind,cross,contract,extraselected}5.tsv` and source witnesses `{qa_hidden_wide_plain,head_zero_slot_unbounded_plain,static_module_computed_fail_plain,guard_pos_plainfn_wide_plain}/@entry.moth`.

## Existing findings and active plans checked

[Prior AUD-0138](../closed_audits/AUD-0138-template-corrections-diagnostics.md), open findings, audit log and bug queue. Phase 5.8 of the syntax plan and its exit rules. Reuse earlier coverage outside the delta. Leave general readiness with post-syntax preparation.

## Findings

None.

## Checked and clean

- **Selected versus skipped capacity.** `CapacityBound::prove` preserves typed `MOTH-SYNTAX-0016` reasons for excessive versus unproven bounds. Completed application views retain the receiver location, not the declaration or stale intake. `qa5.tsv` reports selected hidden overflow (3 > 2) at 4:45/6:45; guard-only twins report unproven capacity there. Fitting consumed twins pass. Independent nested receivers reset attribution. AUD-0124-F01 remains corrected.
- **Skipped validation.** Boolean, absent-option, zero-range, conditional and empty-collection paths check independent receivers without executing skipped calls. `static5.tsv` reports computed inactive module failures at 5:30/7:30; `kind_optional_*` at 7:41/9:41. Bounded counterparts pass. Skipped contributions to selected receivers pass. Zero-trip slot arguments report unknown capacity at 8:31/10:31; active unbounded counterparts instead report the real assertion at 4:27/6:27 (`head5.tsv`). Numeric discarded positionals preserve overflow versus unknown and the authored frame bracket (`guard5.tsv`). New Rust assertions check exact one-byte opening spans, reason and multiplicity.
- **Failure precedence and ownership.** Ordinary rewrite installs effective overrides, proves and retires only the original exact view after success. Numeric completion drains remaining obligations in registration order after operand replay. Unchanged-context required arguments still materialise. The numeric helper preserves Dec exponent checks. Saved named, hidden, reversed, header and numeric controls retain their original division/overflow failures, not secondary capacity errors. The fold carries `TemplateError` through `FoldInterrupt::Error`; internal missing inputs and mismatched header sites remain infrastructure failures, not source refusals.
- **Refusals.** Module direct `if`/match still stops at the opener (inferred match 3:8/5:8). Mandatory directive calls select reason 30 ahead of local reason 28 and point at the callee; completed operands and interpreted controls pass. AUD-0131-F01 remains corrected. No new diagnostic schema, wording, label, warning, reporting or command-specific boundary was introduced.

## Limitations

Read-only delta review with saved gate evidence. No integrated qualification, throughput claim, Phase 6 system-wide review, map or typed-helper publication. Terse receipts prove typed locations, not full label presentation. Checked unchanged rendering by trace.
