# AUD-0250: HIR finalisation and link facts

- State: `complete`
- Kind: `Redundancy`
- Area: `frontend.hir.finalisation_handoff` - HIR construction through finalisation and link facts.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: Published main `45c0d2712e40f18f6edbc905ac035a522d14a314`. Static inspection only. No builds, tests or benchmarks in this audit. Gate status not established by the reviewer.

## What was inspected

Paths below use `F = src/compiler_frontend`, `H = F/hir`, `M = F/module_compilation`, `A = F/ast/module_ast`, `B = src/backends`. The four traces identify files, line ranges and consumers. Other handoff paths read for context: `F/pipeline.rs`, `H/{module,hir_builder,hir_builder/metadata,expression_store,expressions,reachability}.rs`, `M/{service,generated/convergence}.rs`, `B/{js/emitter,wasm/backend}.rs`.

typed AST and dense HIR have different semantic responsibilities. Pending catch records describe edges not yet in the CFG and are drained before publication (`H/private_failure_lane.rs:86–130`). Per-block link facts and rooted backend selection serve different lifetimes. Keep them separate. The normal link producer follows formations. No target-specific IR replacement is recommended.

## Authorities read

pinned `AGENTS.md`, `index.md`, audit guide, kind index, Correctness and Redundancy checklists, diagnostic lane guidance, report schema, audit log, open findings, completed log, relevant report sections, `docs/bug-reports.md`, roadmap and relevant plan searches. Compared AUD-0020, 0029–0030, 0041, 0045, 0053–0060 and 0199 in particular. Consulted the style, testing, validation and language routes, compiler storage/stages/failure and link contracts, data-layout failure architecture, build invariants and facade rules, memory/borrow overview, statement `if`, project namespace and progress matrix. File references above identify the inspected paths and tests, not blanket file coverage. Additional context: `H/mod.rs`, `H/validation/structure.rs:188–290`, `H/functions` contracts as consumed by the installer, `B/js/mod.rs:61–81`, `src/build_system/tests/build_assembly_tests.rs:1406–1503` and `tests/cases/template_stored_insert_folded_selector_executable_rejected/{input/client/@mod.moth,expect.toml}`.

## Existing findings and active plans checked

Checked the active queue and archived findings listed above. In particular AUD-0199-F05 covers a different split and AUD-0045-F03 a different diagnostic conversion. No timing attribution is inferred from the wide folded-constant lead.

## Findings

### AUD-0250-F01: Production HIR maintains a reverse span index queried only in tests

- State: `candidate`
- Kind: `Redundancy`

#### Evidence

`H/hir_side_table.rs:624–640,862–876` keeps `SourceSpan → Vec<HirLocation>` as well as `HirLocation → SourceSpan`. Every mapped value (`H/hir_expression.rs:2095–2110`) probes the vector for duplicates. For N distinct locations at one span this does N(N−1)/2 unsuccessful element comparisons. Compaction, pruning and terminator moves also maintain the index (`H/hir_side_table.rs:753–789,819–827,943–960`). Its only query, `hir_locations_for_ast`, is `#[cfg(test)]` (`:1035–1042`). Production reads of the map maintain the map itself.

#### Counter-explanation tested

Multiple locations can share one span, and one location can have several spans. Reversibility is useful in tests, but the only inverse query is test-only. A production reverse lookup would refute this finding.

#### Violated contract or cost

For n locations sharing one span, duplicate prevention compares n(n−1)/2 elements, before compaction and remapping.

#### Root owner

`H/hir_side_table.rs` owns attribution and remapping.

#### Suggested correction

Gate the inverse field and its maintenance on test builds, not the primary attribution writes.

#### Fix scope and preserved invariants

**Keep** the primary AST attribution, diagnostic source and exact authored terminator marker. These answer different questions. Validation reads those directions (`H/validation/blocks.rs:81–149`), not the inverse list. Reversibility in the side-table comment does not require an eagerly materialised production index. If multiple source spans for one location are required, deriving the inverse from the primary span alone would be lossy.

#### Required validation

Keep the shared capture-span and moved-terminator checks in `H/tests/hir_match_lowering_tests.rs:1122–1126,1594–1609` and `hir_never_lowering_tests.rs:1374–1430`. Verify source lookups on the surviving locations after compaction and a non-test build without the inverse. The bug queue's wide folded-constant timing is an existing unverified lead, not a new finding or proof of attribution here.

#### Linked findings

The wide folded-constant measurement in the bug queue does not establish its cause.

### AUD-0250-F02: Private failure splitting repeatedly moves the remaining producers

- State: `candidate`
- Kind: `Redundancy`

#### Evidence

`H/private_failure_lane.rs:205–245,269–281,423–449` splits just the first producer, transfers the entire remaining statement vector into a fresh success block and processes that suffix again. For N consecutive splitting definitions the suffix lengths are N−1 through zero. `split_off` moves N(N−1)/2 statement elements in total, not deep clones. The old prefix vectors also retain their previous capacity. Updates can move the suffix again when appended to write-backs. This is structural accounting, not measured runtime or RSS.

#### Counter-explanation tested

Each producer requires a distinct failure decision. The intervening statement runs need not be moved into every preceding continuation.

#### Violated contract or cost

Moving each suffix repeats n(n−1)/2 element moves and retains old prefix capacities.

#### Root owner

`H/private_failure_lane.rs` owns statement transport into the routed blocks.

#### Suggested correction

Keep the N required success/failure decisions. Take the original statement sequence once when a split is needed, consume it in order and distribute each intervening run to its final continuation. Keep the moving CFG worklist for newly routed handlers. Retain producer IDs, authored locations, success-only writes, guard selection, operand dispatch/exits (`H/hir_side_table.rs:475–504`) and deterministic receipt/remap semantics. No new IR or second classification pass. Separately, `rewrite_bodies` can take `(id, entry)` directly from each function instead of collecting IDs and searching the same vector for each (`:206–214,733–748`).

#### Fix scope and preserved invariants

Keep success-only write-backs, guard choice, producer IDs, original terminator, operand exits, source attribution and deterministic block receipts.

#### Required validation

Extend `H/tests/private_failure_lane_tests.rs:110–157,291–409` with several checked producers in one initial block, a mutable update and a shared handler. Check result order, failure before later effects, original node/span pairing and the original terminator on the final success continuation. Preserve the fast-trap and entry-narrowing controls. AUD-0199-F05 covered a guard split, not repeated suffix transport.

#### Linked findings

AUD-0199-F05 concerns a guard split, not suffix transport.

### AUD-0250-F03: Failed HIR capture prepares warnings that the report discards

- State: `candidate`
- Kind: `Redundancy`

#### Evidence

`M/service.rs:586,921–929` and `M/generated/materialisation.rs:780–791` pass the accumulated warning bag through `M/stages.rs:32–49`, `F/pipeline.rs:690–715` and `H/hir_builder.rs:110–136,297,652–699`. On a diagnosed failure the builder takes the bag, attaches foreign handles to warnings and rebuilds a mixed bag. `F/compiler_messages/diagnostic_bag.rs:132–146` calls `prepared_batch.rs:230–239`, which drops those warnings **before** preparation (`diagnostic_bag.rs:79–85`). `F/pipeline.rs:762–794` repeats this on borrow diagnostics. The final report is correctly error-only. The redundant part is the upstream ownership transfer, not the final filter.

#### Counter-explanation tested

The error needs a foreign source site and matching context. The warning batch does not, because preparation drops warnings before processing a diagnosed result.

#### Violated contract or cost

Transferring successful warnings into the failure lane rebuilds a mixed bag for no reader.

#### Root owner

The service and generated transaction own successful warnings, while the builder owns lowering failures.

#### Suggested correction

Keep successful warning bags with their existing service/transaction owners. Pass only the actual error and its source owner into failure capture, as late HIR installation already does (`M/generated/convergence.rs:1585–1598`). Remove the prior-warning parameter, builder field and setter through their callers. Keep foreign-site attachment on the error, paired type/path/string context, infrastructure precedence and success warnings.

#### Fix scope and preserved invariants

Retain error source ownership, typed context, infrastructure precedence and successful warning publication.

#### Required validation

Preserve `M/tests/stages_tests.rs:39–155`'s one typed error, exact foreign primary and absence of warnings. Exercise the warning-bearing success and later borrow-failure cases at the service boundary rather than retaining a setter to stage the test. See `docs/compiler-design-overview.md:221–234`.

#### Linked findings

Distinct from AUD-0045-F03 root-domain conversion and AUD-0053-F07 wrappers.

### AUD-0250-F04: Retained and pending blocks enumerate successors separately

- State: `candidate`
- Kind: `Redundancy`

#### Evidence

`H/reachability.rs:370–380` visits latent handler successors with `for_each_terminator_target`, but `:1008–1019,1557–1585` enumerates retained successors in a second exhaustive match. Compare `H/utils.rs:16–28,68–75,88–132`: same Jump, then/else, success/failure, ordered match arms, break/continue and terminal cases. The real difference is rejection of `Uninitialized`. Keep that explicit check and collect via the existing `terminator_targets`; remove the second edge table. In `H/private_failure_lane.rs:223–225,560–562` use the callback directly where successors only feed a queue.

#### Counter-explanation tested

Uninitialised terminators must fail. Retained successor vectors serve callers without HIR, but their creation need not duplicate the edge definition.

#### Violated contract or cost

Each new terminator must be maintained in two exhaustive read-only edge projections.

#### Root owner

`H/utils.rs` owns read-only terminator traversal.

#### Suggested correction

Reject uninitialised terminators explicitly, use the existing edge visitor to collect retained successors and pass it directly to queue consumers.

#### Fix scope and preserved invariants

Keep retained vectors for replay, successor order, pre- and post-install liveness and target pruning separate.

#### Required validation

Keep retained successor vectors: later root selection replays them without HIR and preserves cross-function diagnostic order. Do not merge pre-install and post-install reachability or backend proof-pruned liveness. Preserve `H/tests/reachability_tests.rs:524–604,688–824,1126–1170,2023–2075`, including malformed-input failures. Add coincident destinations to the edge-order check if not already covered at the helper. This is distinct from AUD-0041-F01's cross-module root walks and AUD-0059-F06's validator checks.

#### Linked findings

Distinct from AUD-0041-F01 root walks and AUD-0059-F06 validation checks.

## Checked and clean

The per-block projection, latent handler edges and rooted backend selection have different lifetimes. Pending catches are drained before publication. The normal link producer follows closure formations.

## Limitations

generic/trait/binding migration, ordinary expression/statement lowering, constraint or structural validation internals, closure language design, template/TIR migrations, numeric proofs, borrow solver, builder orchestration, JS/Wasm code generation, diagnostic storage/rendering and previously logged work. Adjacent lines were read only to establish producers, consumers, counterexamples or regression owners. No claim about the dirty branch, other revisions, speedups or end-to-end reproduction.
