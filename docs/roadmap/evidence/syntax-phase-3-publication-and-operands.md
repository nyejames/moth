# Syntax Phase 3: publication, operand order and runtime handoff

Local feature candidate based on `8815322b8fdbfc23a041a71d86ad37540854440a` in the official `feature/wiring-official-handoff` worktree. No grammar, canonical branch, integration readiness or target capability change. Raw commands, inputs and results are retained locally under `tmp/syntax-phase3-8815322/`. The compiler baseline and candidate use Rust 1.99.0 and Node 24.21.0 with native `Math.f16round` on Darwin arm64.

| Prerequisite | Actual-tree result |
| --- | --- |
| Completed const graph publication | Ordered-group transaction checks reject invalid live or staged slots without publication. The folded collection control preserves shared versus equal-distinct child identity through public transport and consumer-local reconstruction (`folded=21,21,11,11`). The distinct direct/re-exported callable case renders `direct=2 reexported=3 distinct=1 untouched=1 repeated=1` and verifies runtime materialisation, not whole nominal import. Component and source-package resource pieces survive without rendered URLs or donor-local IDs. |
| Production access and provenance | Strong H1 rejects a later write with a forwarded observer still live (`MOTH-BORROW-0007`, `invalid_mutable_access.aliased_value_requires_exclusive_access`, `input/@entry.moth:21:6`). Strong H3 renders `before=1 after=2` in each profile. The retained original H1/H3 input and expectation digests match. Const stale/reinstalled reference refusals and disjoint access are separate checks of interpreter access, not a runtime borrow or topology proof. |
| Authored operands | The Phase 2 compiler reordered named effects `123` instead of `231` while storing the correct fields. It deferred computed reads until after later mutation, ran the last-written named operand before an earlier failure (`312` instead of `12`), and accepted a retained projection before overlapping parent replacement. It also omitted the live-writer acquisition label from an illegal copy read. On identical inputs and expectations in each HTML profile, Phase 2 passed 1/6 and Phase 3 passed 6/6. |
| TIR to runtime HIR | Imported and re-exported wrappers rebuild in the consumer's TIR store. The verified runtime expression and slot applications lower from owned neutral payloads after releasing TIR. Exact overlay identity, contextual resource origins, nested wrappers, lazy fallback and repeated single evaluation have focused Rust and HTML witnesses. The real build-service profile comparisons check HTML semantics and diagnostics. |
| Target refusal | HTML-Wasm scalar const slots render `7/3` in both profiles. Reachable nonempty folded collections reject with `MOTH-RULE-0064`, `unsupported_backend_feature.non_empty_collections`, at `input/@entry.moth:7:37` in both profiles. Separate controls refuse reachable map construction, struct construction and variants with payloads. A reached generated numeric operation refuses on its provider site; a dormant generated body and dormant maps impose no target requirement. No whole-Wasm profile snapshot or aggregate support is claimed. |

## Correction boundary

HIR stages earlier deferred work only when a later prelude, control-flow edge or layout permutation could overtake it. A reordered constructor captures the shortest necessary prefix of the pending operands; literals, completed defaults and stable loads need no extra capture. Map keys precede their values. Shared captures keep source access live without copying or granting write permission to a readonly child. Call reservations and operand ledgers remain call-specific.

The positive capture test writes through the pinned path and reads the same update through an independently supplied alias. The two overlap directions and the readonly-child test preserve source access checks. An illegal copy read identifies the authored read and live writer; the legal read after last use builds in both profiles. The failure case observes early effects, skips later work and catches the intended failure. `runtime_call_copy_operand_order` and the ordinary-call live-writer refusal pass unchanged.

A terminating store now retains a formal reachable through a staged nested allocation or a symbolic scalar entry fact, even without a returning lane or conditional replay. The six focused Rust controls compare inline, staged and explicitly copied collection/scalar values and check both the public `may_retain` fact and the caller's optional transfer status. Const execution, public graph publication, runtime template handoff and target capabilities keep their existing owners.

## Deferred or unnecessary

- Direct and re-exported whole nominal imports still reach `MOTH-RULE-0068` at `@entry.moth:3:13` in the isolated frontend controls. The existing projected-copy refusal is separate. Whole imported nominal runtime materialisation stays in the Custom Type cutover. Folded maps still reject and remain a bracket cutover obligation.
- No change is necessary in const publication or TIR/runtime representation on this evidence. The existing template head-chain copy cleanup is not a correctness prerequisite and no cost improvement is claimed. Final syntax, transparent `String` as `[Char]`, frontend readiness and selected-signature work keep their existing roadmap positions. These checks do not establish a complete runtime lifetime-topology solver.

## Validation

- `just fmt-check` and `just clippy` passed.
- `cargo test --locked --quiet -p moth --lib <filter> -- --format terse`: 1,096 passing selections in 13 filters spanning HIR expression and guard lowering, production borrow, HTML profile parity, const freeze and refusal, folded values, interface closure, runtime template handoff and target gates. The Darwin linker's compact-unwind size warning did not fail the tests.
- `target/debug/moth tests --tag <tag> --terse`: `borrows` 441/441, `choices` 146/146, `collections` 185/185 and `hashmaps` 83/83, with overlap between tags. `moth tests --case <id> --terse`: 64/64 across 50 retained IDs; the stronger G3 and release overlays add 10/10. `verify-reviewed-operands.sh` compares the same six expectations on both compilers in each profile.
- `cargo test --locked --quiet -p moth-mon -- --format terse`: 108 tests and one doctest. Compiler `mon_syntax_parity`: 33 tests. `moth tests --list` retains all 3,576 prior case entries byte-for-byte and adds six. The audit inventory has 3,582 cases and 4,167 backend expectations, not 4,167 executions.
- `just test-honesty-audit`: zero hard findings and zero inventory policy or declared-ledger integrity violations. `moth check docs --terse` was clean; `moth build docs --release` built 95 files. The rendered progress page labels the operand tests as current Alpha coverage; the cheatsheet still describes the planned transparent alias separately.

No cache maintenance, full integration suite or merge-readiness gate was run.

## Independent Slice review

Accepted the scoped Phase 3 checkpoint. The reviewer traced the shared HIR capture path into borrow checking and JS lowering, checked retained heap and scalar effects on terminating calls, and compared both profile overlays and all historical inventory rows. They verified all eight audit outcomes, the nearby rejection and positive last-use control, and the limits of const transport and target evidence. The review corrected two handoff paths in the incidental bug reports; no executable change or new capability claim followed.
