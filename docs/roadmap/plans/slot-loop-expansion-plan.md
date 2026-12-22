# Extend slot loops beyond direct placement

| Status | Current slice | Blockers | Next action |
| --- | --- | --- | --- |
| Queued | Design and baseline | Qualified V1 templates, published value slots and captures, migrated callable constraints and settled head comments | Compare the portable representation with ordinary loop semantics |

A package author should be able to render a product's price and conditionally
include a row without first building an array of strings. Keep the same
behaviour when the wrapper moves behind a module or package facade.

Reuse the [value slot](../../template-value-slots-design.md) predicate and
capture machinery. This plan adds computation over each collected element.
Keep whole-value predicates and their publication in the earlier cutover.

The [slot-loop reference](../../docs/templates/slot-loops.mtf),
[header grammar](../../docs/template-directives/slot-loops.mtf) and
[bracket design](../../unified-bracket-construction-design.md) define today's
boundary. [Ordinary collection loops](../../docs/loops/collection-loops.mtf)
own step and index semantics. The [original implementation results](../evidence/structural-slot-loops.md#phase-8b-results)
supply comparisons. Scheduling this work does not by itself legalise any
rejected source. Resolve the decisions below before changing each contract.

## 1. Baseline and non-negotiable behaviour

- [ ] Read [AGENTS.md](../../../AGENTS.md), the routed template, collection,
  Custom Type, memory, diagnostic and publication authorities and the current
  support matrix. Mark the roadmap bullet active at startup. Record the
  checked revision, feature configuration and
  measured baseline locally. Source paths below start at `src/compiler_frontend/`.
- [ ] Trace one local, exported, re-exported and projected wrapper through
  `ast/templates/template_head_parser/control_flow_suffix.rs`, slot layout,
  TIR preparation, folding, `folded_template.rs`, `folded_value.rs`,
  `ast/templates/tir/public_const_rebuild.rs`, runtime handoff and
  `hir/hir_expression/templates/render_append.rs`. Inventory all consumers
  of `TemplatePiece::SlotLoop`, `LoopItem`, `LoopIndex` and the source header.
- [ ] Start with `slot_loop_local`, `slot_loop_publication`, `slot_loop_ordering`,
  `slot_loop_table` and every probe in `slot_loop_operations_rejected`.
  Map each refusal to the operation and related loop site before moving
  an admitted case. Use an ordinary loop over a concrete value as the
  independent expected result. Keep precise negative neighbours.
- [ ] Preserve explicit growable source types, optional keys, mandatory item,
  optional original I32 index, one-level grouping, no shadowing and separate
  loop scopes. A missing source has zero elements. An empty string in a
  collection of strings is one element. A supplied empty collection can
  satisfy a presence guard. Skip evaluation of contributions used solely for presence.
  Capture value arguments once in caller order before replay. Check all
  declarations even for absent guards, discarded values and zero trips.
- [ ] Keep support for nested loops over distinct slots. A loop sharing a
  wrapper head over an available collection still wraps the aggregate once.
  This grants no receiver, spread, fallback or extra values in a slot-loop
  head. Keep map and fixed source annotations rejected. Compatible fixed
  values can contribute under the existing composition rules.

## 2. Prove portable reads before executable expressions

- [ ] Start with immutable common-field reads on the item and a Boolean item
  or Boolean field as a condition. Specify the allowed projection depth,
  receiver visibility, nested capture identity and result typing in the
  canonical references before admitting them. Preserve payload privacy,
  missing-member errors and an invalid non-Bool condition. Leave arbitrary
  expressions and calls rejected at this stage.
- [ ] Resolve the member and type once during wrapper preparation. Reuse the
  existing typed field and conditional machinery. Compare representing the
  small read in the shared local/portable pattern with reusing an existing
  typed expression handoff. Choose the smallest representation that retains
  stable public identities, occurrence roles, outer binding levels and
  consumer remapping. Never store donor-local expression IDs, TIR, scopes or
  executable bodies in the public pattern. Keep diagnostic spans out of
  semantic equality. Include changed semantic facts in fingerprints.
- [ ] Extend `ast/templates/tir/preparation.rs` validation and the actual consumers together.
  Fold selected reads through the existing const owner. Runtime code reads
  the captured item through ordinary HIR places and borrow checks. Preserve
  lazy conditions, zero-output versus selected empty output, repeated
  accesses and source provenance. No branch-specific evaluator or backend
  member lookup.
- [ ] Demonstrate equal output for direct, named and positional sources,
  constants, ordinary runtime calls, const helpers, generics and two facade
  hops. Change only a donor field or condition and compare fresh and live
  rebuilds. Test inaccessible private types, invalid payload access, nested
  same-name rejection and a discarded invalid expression. Measure growth
  with repeated applications before widening the operation set.

## 3. Constant signed steps

- [ ] Confirm the header position and declaration-time constant requirement
  against the ordinary parser and existing `slot_loop_step_rejected` input.
  Resolve a signed nonzero fixed-width integer once under declaration
  visibility. Omission keeps the normal forward walk. Reject a known zero
  before testing emptiness. Keep dynamic or capture-dependent steps gated.
- [ ] Publish the resolved step through the existing source pattern,
  reconstruction, fingerprint, dependency and runtime handoff owners.
  Reuse the signed collection cursor and normal HIR iteration. Preserve
  source indices, negative start at the last member, exact overshoot,
  `I64` minimum and one source capture. Never negate the minimum in its
  own width. Charge actual visits, including nested loop budgets.
- [ ] Trace the bound from the owned slot source into `ast/templates/tir/capacity_proof.rs`.
  Prove selected membership with checked arithmetic for positive and
  negative steps. Keep unknown bounds conservative. Check zero, one,
  exact-fit and overflow, empty input, wide strides and nested repetitions.
  Compare literal and imported constants, donor-only step edits, wrong
  types, zero diagnostics and exact index/output pairs.

## 4. Character sources

- [ ] Reconcile the bracket design's character direction with the V1 refusal
  in both slot references. Define the character receiver using the existing
  transparent `String` alias. Keep a collection of strings distinct.
  Resolve element versus splice before traversal. No implicit splitting of
  elements in a collection of strings.
- [ ] Reuse Unicode scalar traversal for folded and runtime text, including
  reverse steps and scalar indices. Preserve strings as structural resource
  values until character observation is legal. Reject unresolved resource
  or site-root text at that observation without guessing a URL, losing the
  asset origin or making the builder inspect source.
- [ ] Replace only the newly supported parts of `slot_loop_text_source_rejected`.
  Test multibyte scalars, combining sequences, empty input, alias spelling,
  repeated use, known and unprovable fixed bounds, nested slots and donors.
  Confirm one scalar per visit, including when UTF-8 width differs.

## 5. Decide the remaining operations separately

The following extensions need explicit decisions. For each, take a real
package example and compare the cost and diagnostic quality with preparing
values in an ordinary loop. Keep a targeted refusal until its proof is ready.

| Candidate | Required decision and evidence |
| --- | --- |
| Indexing, arithmetic and computed conditions | Use ordinary typing, checked failure and recovery rules. Demonstrate evaluation count, bounds failures and constraint evidence through imports. |
| Calls, including private helpers | Establish allowed targets, retained call contracts, stable donor reachability, effect order and package privacy. Do not expose private names or copy a body per application. |
| Per-item nested iteration | Distinguish a collection derived from an outer item from an independent slot. Prove binding levels, shared access, zero trips and combined expansion limits. |
| Dynamic steps | Settle source and step timing, visibility, failure ownership and publication. Test zero on empty input, call effects and signed extremes before admission. |

- [ ] Implement only agreed operations through the shared expression owners.
  Update the owning references and tests in the same slice. If one requires a
  second evaluator, executable duplication or unresolved ownership, keep the
  restriction and record the reason, prerequisite and reopening example in
  the roadmap before retirement. Do not silently widen the public pattern.
- [ ] Keep receiver-dependent imported text inserts, runtime builder slots,
  immutable results from statement loops and general Wasm collection lowering
  with their existing owners. Constant applications must fold before target
  lowering. Check the HTML-Wasm refusal for reachable unsupported runtime
  collections, including empty input. Reassess the gate against actual target
  capabilities at activation.

## 6. Integration and retirement

- [ ] Compare local and imported checks, HTML runtime output, folded
  HTML-Wasm output and precise capability errors after each admission.
  Verify the original operation site and secondary loop or donor label for
  every remaining refusal. Test repeated and interleaved slot keys, discarded
  expressions, CSS order, real Core table markup and asset liveness.
- [ ] Measure preparation, public pattern size, reconstruction, fold work,
  borrow validation, live memory and emitted size with matched single,
  repeated and nested inputs. Investigate growth per application or per
  wrapper copy. Keep raw data local. Resolve material regressions.
- [ ] Run focused TIR, publication, HIR, borrow and integration checks, then
  `just validate` at the integrated boundary. Follow the
  [validation policy](../../developer-docs/style-guide/validation.mtf)
  for affected features, release docs and `just validate-full` before main.
  Update public and developer references, progress, affected index and stale
  audit rows. Remove this plan and its roadmap entry in the completing change.

## Slice review

Trace each newly supported operation from declaration to both output paths.
Verify one semantic owner, bounded storage, exact caller order, portable
identity and the absence of stale refusal branches. Review negative neighbours,
unchanged restrictions, measured costs and the final diff before retirement.
