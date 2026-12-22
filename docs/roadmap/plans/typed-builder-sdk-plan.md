# Typed builder SDK for static content

| Status | Current slice | Blockers | Next action |
|---|---|---|---|
| Queued | None | Exported nominal receivers, ordered folded route fragments and shared check/build planning | Trace a route from registration to output |

An external Rust builder should load a catalogue from Moth constants without
running guest code. Extend `moth::builder` and the existing
`moth-builder-fixture`. Keep game rules in the fixture. No engine dependency,
new source directive, trait composition, MON round trip or Wasm requirement.

The [Mothagy builder contract](https://github.com/nyejames/mothagy/blob/master/docs/engine-design.md#31-builder-contract)
is a consumer example. A successful experiment lets a Rust host launch a
scenario using a Moth-authored catalogue while Rust still supplies gameplay.

## 1. Register typed entry destinations

- [ ] Trace `BuilderDefinitionDraft::finish`, `BuilderSurface` and
  `BuilderRootSlotSchema` on the activation tree. Expose the existing entry destination contracts
  through one immutable public surface. Retain text defaults and the
  distinction between one value and ordered content. Use the shared
  package and export identity for nominal elements.
  Check invalid and duplicate names at registration. Resolve the export
  through the normal graph before checking an affected insert. Never
  inject a source binding or activate an imported entry.
- [ ] Let the fixture provide `ActorDef`, `Resource`, `Scenario` and `Launch`
  through an explicit package facade. The fixture selects exactly one
  catalogue entry for a launch. Reject multiple selected catalogue entries
  before resolving a launch. Dormant entries supply nothing and an entryless
  package owes no launch. Register `actors`, `resources` and `scenarios` as
  sequences and `start` as one required `Launch`. Test the same nominal type through
  aliases and re-exports. Reject missing or private exports, local
  lookalikes, runtime contributions and unknown destinations.
- [ ] Accept the following selected entry with declared constants in scope.
  A stored insert still fills its immediate wrapper. Preserve entryless
  package builds and HTML text and route behaviour.

```moth
[in resources:[power]]
[in actors:[generator][vehicles]]
[in scenarios:[tutorial][battle]]
[in start, Launch::Scenario(battle.id)]
```

## 2. Read values and schemas

- [ ] Extend `src/builder/compiled_project.rs` with read-only views bound
  to a successful compilation. Use the existing entry assemblies, fragment
  positions, canonical interfaces and `PublicFoldedValue` graph. Reject
  handles from a different compilation. Keep AST, TIR, HIR, interners and
  private declarations out of the public API.
- [ ] Preserve entry, insert, iteration and element order. Expose exact
  scalars, structural strings, options, sequence boundaries, ordered maps,
  common fields and active payloads. Distinguish absent, empty and repeated
  values. Resolve shared allocations within their graph and retain
  occurrence origins separately. Bound traversal. No cloned parallel tree.
- [ ] Read logical type identities, declared fields, variants, completed
  defaults and available constraints for reachable schemas. Distinguish
  declared alternatives from a value's selected variant. Preserve source
  and resource origins through helpers, defaults, projections and imports.
  Diagnose unsupported persistent members at their declaration with a path.
  The consumer decides which schemas it can persist.
- [ ] Use explicit typed definition references and application-owned durable
  keys. Reordering declarations, moving a file or changing a display name
  must not change a supplied key. Keep allocation identities, compiler
  ordinals, layout, live handles and save identities separate.

## 3. Validate once before emission

- [ ] Trace `src/builder/project.rs`, `src/projects/check.rs` and the shared
  assembly path. Give the SDK a check path with the same selected definition
  and domain validation as build. The CLI can only use an installed surface.
  Keep validation free of writes, guest execution and lowering. Reuse the
  validated result for emission. Don't call a side-effecting build to check.
- [ ] Accept structured builder diagnostics with owner-bound primary and
  related sites. Test duplicate keys from two loop iterations and two
  packages, missing dependencies and unresolved launch targets. Check
  absent and duplicate start inserts in the shared receiver checks.
  Require stable order, both conflict origins and the same reasons
  in check and build. Retain typed infrastructure failures separately.
- [ ] Let the fixture resolve exactly one default launch against included
  scenarios, independent of order. Reject the entire candidate before
  replacing a prior catalogue. Preserve the previous manifest on failure.

## 4. Prove the public boundary

- [ ] Extend `crates/moth-builder-fixture/tests/whole_workflow.rs` through
  public APIs only. Assert the resulting native catalogue, selected scenario
  and resolved references. Include a prebuilt sequence, empty loop, repeated
  equal values and an asset observed twice but emitted once. Exercise a
  changed default, resource and dependency through rebuilds. Verify no
  implicit import registration or accidental activation of dormant content.
- [ ] Compare a concrete catalogue definition built directly with one from
  an imported const helper through a re-export. Assert repeated instances,
  completed defaults and resource origins. Record any need for generic
  const evaluation separately. Never execute a runtime handler to load data.
- [ ] Keep output reservation and publication in the existing build owner.
  Preserve the native unsupported-capability check until real lowering
  lands. Review allocations and deletion opportunities. Run fixture,
  affected route, check and writer tests under the
  [validation policy](../../developer-docs/style-guide/validation.mtf).

## Final Slice review

- [ ] Trace a launch across a package boundary using only public APIs.
  Compare check and build diagnostics and verify failed rebuilds preserve
  the last valid catalogue. Record validation results and target limits.
- [ ] Update [builder documentation](../../developer-docs/project-builders/overview.mtf),
  build and compiler handoffs and the packages and builders matrix. Retire
  this plan and its roadmap entry together.
