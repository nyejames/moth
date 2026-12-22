# AUD-0152: Discarded operands - diagnostics

- State: `complete`
- Kind: `Diagnostics`
- Area: `frontend.ast.required_template_calls` - discarded validation, static non-entry proof and expression depth and immediate consumers (Phase 5 exit delta)
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `a1b06e7d99..57dda1eb78` on `feature/wiring-official-handoff`. 865 focused Rust tests, 12 HTML/HTML-Wasm outcomes across eight primaries, 278 CLI checks (108 accepted, 170 expected refusals including two malformed positional-arity controls), `just fmt-check`, `just clippy`, `target/debug/moth check docs --terse` and `target/debug/moth build docs --release` (95 files). All passed serially. No integrated qualification.

## What was inspected

All 18 changed paths via diff, including `templates/{template_control_flow/validation,template_folding,tests/ordered_construction_tests,tir/{capacity_proof,expression_constness,expression_overlays,preparation,store}}.rs`, both `ordered_named_slot_replay` files and eight documentation/record paths. Adjacent AST owners: `fixed_capacity`, `const_eval/mod`, `const_values/{binding,const_execution/eligibility}`, `expressions/{expression_store,function_calls}`, `module_ast/emission/emitter`, `templates/{error,tir/{view,fold/{control_flow,reducer}}}`; diagnostic `families/calls_data` and `render/{calls,mod}`.

## Authorities read

`AGENTS.md`, audit guide, kind index, Diagnostics checklist, recording rules. AGENTS, audit/Diagnostics/recording routes, reservation, log, queue, prior AUD-0145/146/148/150 and four predecessor reports; Phase 5 exit, compiler/build/data-layout, B11/B19–26, S10, progress, canonical language and style/testing/validation routes. Static review of packet, commands, Rust receipt, cast baseline, paired/depth/header receipts and representative sources. No execution, integrated qualification or independent full-render verification.

## Existing findings and active plans checked

[Prior AUD-0145](../closed_audits/AUD-0145-template-boundaries-diagnostics.md), open findings, audit log and bug queue. Phase 5.9 and the exit controls in the syntax migration plan. Retain existing coverage outside the affected delta.

## Findings

None.

## Checked and clean

- **Cast policy.** Ordinary guard-only casts no longer produce the erroneous `MOTH-RULE-0083` seen at 2:48/4:48 before correction. Required arguments still report 0083 at 3:53/5:53; required literal initializers at 2:26/4:26. Nonconstant initializer references correctly fail earlier with 0053. Surplus positional controls establish 0052, not numeric eligibility.
- **First refusal and attribution.** Inactive nested conditions and range bounds distinguish unknown capacity from proven 3 > 2 using `MOTH-SYNTAX-0016` at the authored receiver (6:39/6:46, plus two method-schedule lines). Fitting twins pass; selected twins instead reach the callee assertion. Deep range and collection-step controls preserve the late receiver at columns 16460 and 16467 respectively. Rust assertions check one primary, opening-byte span and typed bound facts.
- **Ordering and exceptions.** Heap traversal restores sibling order and preserves early escaped-insert and error exits. Constant-path collection is membership-only. Exact-view/body/head reuse cannot suppress later selections: the selector executes independently, and failed proof terminates the fold. Missing inputs and header/site mismatches remain infrastructure failures; live transfer stays distinct from `FoldInterrupt::Error`.

## Limitations

Affected handoffs only. Read-only inspection and saved evidence. No integrated qualification or Phase 6 system-wide review.
