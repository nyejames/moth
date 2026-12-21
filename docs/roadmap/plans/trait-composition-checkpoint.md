# Trait composition feasibility checkpoint

| Status | Current slice | Blockers | Next action |
|---|---|---|---|
| Design review only | None | Static field evidence, reusable limits, typed template publication and a second builder | Compare two real consumers with concrete controls |

Use the [composition design](../../trait-composition-design.md). This
checkpoint can finish with a decision to wait. Do not add a runtime type,
reserved syntax, future representation or a second generic evaluator.

## Prove the need

- [ ] Model one package-defined building with two independent component
  types and repeated instances. Compare a closed variant and concrete const
  helpers. Repeat with a non-game handler package. Identify precisely what
  cannot cross a package boundary or link without the proposed extension.
  Keep an ordinary data-only manifest as a control.
- [ ] Check `#[TRAIT]` and a field-supplied receiver against the same
  ordered template. Include a wrapper, stored helper, re-export, generated
  sequence, empty loop and inactive invalid child. Require local failures
  for missing conformance, wrong access, runtime input and ambiguous grouping.
  Confirm that no case needs a standalone trait value.

## Trace the cost

- [ ] Follow one configuration from retained syntax to the folded graph,
  public evidence, selected entry and concrete executable dependencies.
  Trace a data-only use separately. Changing only a method body must rebuild
  selected code. Changing conformance, a default or a resource must refresh
  the affected consumers. Removing a contribution must drop its exclusive
  demand without changing source discovery.
- [ ] Compare an exact sequence with a runtime choice between two compiled
  sequences. Preserve order, repetition, early failure and cleanup. Check
  shared projections, borrowed results, indirect escape and non-suspension
  through an imported call. Identify any missing effect or lifetime facts
  before proposing lowering. No whole-program type inference at link time.
- [ ] Estimate generated instances and bound expansion for zero, one,
  twenty and many repeated contributions. Record what requires measurement
  on a future prototype. Separate configuration cost from live actor count.

## Final Slice review

- [ ] Recheck both consumers against the concrete controls. Distinguish
  demonstrated gaps from proposed syntax and unmeasured costs.

- [ ] Return a go or defer decision with the failing controls, minimum
  semantic change, diagnostic examples, affected owners and measurable
  costs. If justified, schedule a separate implementation plan after the
  required safety proofs. Otherwise leave the reopening evidence in the
  roadmap. Remove this checkpoint and its entry when the decision is made.
  No other milestone waits on a positive outcome.
