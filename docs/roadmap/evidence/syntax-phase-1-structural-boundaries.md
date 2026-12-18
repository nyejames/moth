# Syntax Phase 1: current structural boundaries

Baseline: accepted Phase 0 `7e587aea79fa0bfc8bf75e1f81f02a0a24dfa2fd`. Nye designated `moth-new-syntax` as primary development at that revision. This slice was developed on `feature/wiring-official-handoff`. It changes scan dispatch, not grammar, semantic support, target support or source layout.

## Current owners and cutover deletions

| Boundary | Phase 1 decision |
| --- | --- |
| Stage 1: `tokenizer/{lexer,schema,line_scanning,newline_handling,text_modes}.rs` and `utilities/token_scan.rs` | Keep `lexer::line_initial_match_arm_header` for signed-literal tokenization; the AST cannot recover sign spelling after tokenization. The physical-line arrow query feeds Stage 2 qualified-arm classification only. Physical closer layout and Stage 4's post-closer `=>` check are separate. Newline normalization and raw/quoted/foreign payload modes answer lexical questions; the bounded nesting helpers support retained token views. Move Alpha-only clients with their Phase 4 consumers. |
| Stage 2: `declaration_syntax/{declaration_shell,signature_members,record_body,struct,choice}.rs` and `headers/{top_level_classifier,header_dispatch,trait_headers}.rs` | Keep the source-owned shell/ranges, actual declaration and trait parsers, and `match_body_floor` for malformed `name:` without a phantom scope. Each known-name routing decision uses one shallow classification, including `of ... must`; a first-seen name needs no duplicate lookahead. Directive preflight may classify the same follower separately to decide attachment; dependency-selection termination is another consumer. Keep the physical qualified-arm-vs-choice distinction until Phase 4 replaces the old pattern and choice boundaries. |
| Stage 2: `headers/{file_parser,start_capture}.rs` | The entry walk treats `COLON/END` as executable depth only outside delimiter nesting; declarations consume their own ranges. Only direct root templates reach const/runtime fragment partitioning; nested templates stay in the enclosing callable or selected branch. Keep this depth until Phase 4 owns equivalent brace/head boundaries. Grouped-EOF opener lookup remains a cold diagnostic, not a second routine parse. |
| Stage 4: `ast/{expressions/parse_expression_dispatch,statements/match_arm_boundaries}.rs` and body/branch dispatch | A complete expression asks for an arm boundary only when the next token can continue it. The ordinary arm query returns only a boolean; malformed `->` still reaches the dedicated separator error. The after-closer check accepts only `=>`, colon recovery has its own reason, and same-line recovery keeps the actual marker span. Keep the body/parent stop checks until the new grammar removes the shared Alpha ambiguity; do not widen the generic body result for a transient handoff. |

## No-loss ledger delta

| Original case | Owner and purpose | Result and target | Replacement and verification |
| --- | --- | --- | --- |
| `literal_match_negative_literal_arm_boundary` | Stage 1 signed literal and Stage 4 old arm/statement boundary, then HTML runtime output | `html` succeeds without warnings and emits exactly `literal_match_negative_literal_arm_boundary result=negative` | Same case and backend. Preserves the original signed-arm selection; the body now crosses a newline-leading `is`, then meets a `< 0` arm. The baseline and candidate both pass the stronger expectation. |

No case, authored source family or backend block retired or converted. The actual `moth tests --list` outputs are identical (3,576 cases); `moth tests --audit` still reports 4,161 backend executions. The activation ledger and its separately owned semantic negatives carry forward unchanged.

## Matched scan and recovery evidence

Darwin arm64, pinned Rust 1.99.0, Node 24.21.0. Counter-only builds were made outside the official sources, counting entries into the arm separator, symbol classifier and specialized-conformance query, plus tokens visited by each separator/`of ... must` loop. The old and new CLIs consume the same single-source directories. After a shared-target run produced an uninstrumented artifact it was discarded; the accepted candidate used its own Cargo target. Raw logs and binaries remain under `tmp/syntax-phase1-7e587aea/`; no counters or fixtures from the measurement are committed.

Both successful workloads add a guarded `-1` arm and a fallback after their numbered arms.

| Input | Arm scans / token visits, old → new | Header classifications, old → new | Specialized queries / token visits, old → new | Result |
| --- | --- | --- | --- | --- |
| 32 numbered arms, template depth 3 in each numbered body | 193 / 907 → 129 / 744 | 1 → 0 | 1 / 0 → 0 / 0 | Identical release HTML, 15,360 bytes |
| 128 numbered arms, template depth 8 in each numbered body | 769 / 5,515 → 513 / 4,872 | 1 → 0 | 1 / 0 → 0 / 0 | Identical release HTML, 22,809 bytes |
| Balanced 36-pair nested operand with missing RHS | 0 / 0 → 0 / 0 | 1 → 0 | 1 / 0 → 0 / 0 | One `MOTH-SYNTAX-0024`, `@entry.moth:2:50`, identical full diagnostic |
| Existing specialized generic conformance rejection | 0 / 0 → 0 / 0 | 3 → 1 | 4 / 6 → 1 / 3 | One `MOTH-DEFERRED-0001`, `@entry.moth:9:1`, identical full diagnostic |

`cargo build --locked --quiet -p moth --bin data_layout_memory_probe --features detailed_timers,data_layout_memory_probe` built the **uninstrumented** frontend probe. `RAYON_NUM_THREADS=4 data_layout_memory_probe <input>` used one warmup and three serial samples per revision. Times are descriptive, not a speedup claim; the counter and artifact comparisons are the evidence for this slice. Live-report and peak allocator byte deltas are equal for each pair and are not process RSS.

| Input | Median total ms (range), old → new | Live-report / peak allocation bytes, both |
| --- | --- | --- |
| 32 numbered arms plus guarded arm and fallback | 20.990 (20.709–21.542) → 21.333 (20.754–22.990) | 32,252 / 646,375 |
| 128 numbered arms plus guarded arm and fallback | 71.941 (71.825–72.107) → 71.512 (71.166–72.397) | 32,251 / 3,464,431 |
| Malformed operand | 12.012 (11.806–12.376) → 11.385 (11.385–11.467) | 32,486 / 355,027 |

## Focused checks

- `just fmt-check`; `cargo clippy --locked -p moth --lib`.
- `cargo test --locked --quiet -p moth --lib <filter> -- --format terse`: `branching_tests`, `expression_dispatch_tests`, `top_level_classifier_tests`, `parse_file_headers_`, `eval_expression_tests::multiline_comparison_expression_resolves_to_bool`, `source_directive_at_a_match_arm_boundary_is_dangling` (432 passes).
- `moth tests --case <id> --terse`: 20 baseline and 24 candidate backend blocks. The paired controls include `template_control_flow_top_level_runtime_fragment_order` (rendered order and compiled slot placement), `diagnostic_stolen_function_closer_labels_inner_closer` (`unclosed_source_scope.function_body`, primary `6:2`, related `2:18` and `6:1`), grouped call/collection recovery, signed and leading-`is` arms, bad separators, qualified arms, source-directive attachment and trait/declaration collisions.
- `just test-honesty-audit`: zero hard findings and zero integrity findings. `moth check docs --terse` clean and `moth build docs --release` produced 95 files. The rendered home/cheatsheet/progress links still distinguish accepted transparent `String` / `[Char]` from Alpha's separate `String`.
- The sole audit correction clarifies why a repeated `must:` is a duplicate definition and other `must` forms still reach the declaration parser. Independent verification accepted the correction; the paired repeated-name malformed control emits the identical `MOTH-RULE-0043` at `3:7`, one error and no warnings.
- This is a filtered current-grammar checkpoint. It does not qualify final grammar, WASM feature breadth, the full merge gate or cross-host performance. No pruning or branch publication.

## Independent Slice review

The reviewer found no executable correction. They traced the removed APIs through their direct consumers, distinguished the remaining Alpha lookaheads, and checked the exact signed-arm output, entry order and slot placement, diagnostic sites, live inventory and all eight audit records. The review corrected the owner map, workload labels and audited revision in the record above; it did not expand the checkpoint's scope.
