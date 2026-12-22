# AUD-0165: Template receiver and replay style

- State: `complete`
- Kind: `Style`
- Area: `frontend.ast.template_receiver_replay` - Phase 6 changes from bracket and decorator intake through pending and applied receivers, immediate insert routing, slot layout and projection, formatting, TIR preparation, overlay normalisation and owned runtime handoff. Includes changed scheduling, capacity, diagnostics, tests and immediate HIR consumers. Excludes portable publication, folded maps, borrow convergence and independent splice aliasing.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `e58c867264..267827cb9a`. `just validate` passed (9,052 Moth library tests and 4,351 project outcomes), as did 931 focused tests with `benchmark_counters`, 553 template outcomes and `just test-honesty-audit`. Serial debug checks, not release qualification.

## What was inspected

Changed Rust in `src/compiler_frontend/{ast,compiler_messages,folded_value.rs,type_coercion,utilities}` and `src/build_system/resource_unions.rs`. Emphasis on pending declaration and replay data, head/body intake, layout walks, slot projection, expression overlay replacement and runtime handoff. Inspected the changed Rust tests and all modified Moth case inputs and expectations.

## Authorities read

Style guide on failure lanes, imports, readable Rust and prose. Moth formatter, compiler invariants and B19–26.

## Existing findings and active plans checked

The Phase 6 plan, audit guide and kind checklist apply. The coverage log marks the adjacent Phase 4 and 5 scopes stale. The open findings, completed reports and bug queue were checked against this boundary. Checked AUD-0128, AUD-0119 and AUD-0156. The older tuple and unreachable-branch findings in AUD-0042 and AUD-0060 concern different owners.

## Findings

### AUD-0165-F01: Keep invariant failures on the correct lane

- State: `closed`
- Kind: `Style`
- Disposition: Candidate accepted. Separate proven impossible transitions from fallible lookups at the listed sites. Fixed and independently verified. Structured missing-store failures now propagate through both forwarding callers. The remaining invariant branches state their local proof.

#### Evidence

New `expect` and `unreachable!` sites in `templates/{create_template_node,template_head_parser/{head_parser,child_decorators},tir/{store,slot_composition/{schema,contributions}}}.rs` and `statements/numeric_body_completion.rs` include the forwarded wrapper and reserved node lookups, control variants and one-shot declaration queue.

#### Counter-explanation tested

Some variants are excluded by the immediately enclosing match. That supports eliminating the branch or using the structured bug path, not an unqualified panic. Missing store references have fallible neighbours.

#### Violated contract or cost

Unstructured panics lose stage and host context. A missing store entry is not a source diagnostic.

#### Root owner

Each owning projection or state transition.

#### Suggested correction

Remove impossible states where possible, use structured failures for missing store data and `compiler_bug!` only for locally proven invariants.

#### Fix scope and preserved invariants

No swallowed errors or new source diagnostics. Retain queue suspension and exact control order.

#### Required validation

Check pending declarations, numeric completion, slot projection, forwarded wrappers and control tests.

#### Linked findings

None.

### AUD-0165-F02: Expose projected operand inputs at the call site

- State: `closed`
- Kind: `Style`
- Disposition: Candidate accepted. Keep imports local to affected modules and name the span selection. Fixed and independently verified. The affected parser and TIR signatures import the owning types. Role installation names the selected value span.

#### Evidence

`template_head_parser/head_parser.rs:2398–2512` embeds long crate paths and an inline span conditional among nine role arguments. Similar inline type paths appear in changed parser, replay and TIR signatures.

#### Counter-explanation tested

A short qualified path can signal ownership. A multi-line fully qualified type and nested conditional displace the facts readers need to compare.

#### Violated contract or cost

The spread witness, operand span and receiver position are difficult to distinguish.

#### Root owner

Changed signatures and the role installation call.

#### Suggested correction

Use module imports and name the selected span. Keep the supplied role and call order explicit.

#### Fix scope and preserved invariants

No new forwarding type or change to span fallback.

#### Required validation

Check role and error-site regressions.

#### Linked findings

None.

### AUD-0165-F03: Name intake root routing facts

- State: `closed`
- Kind: `Style`
- Disposition: Candidate accepted. Use the same named entry for intake and layout. Fixed and independently verified. Construction and layout use the same generic entry. Pending targets stay optional and stored-member propagation is monotone.

#### Evidence

`tir/construction_context.rs:102,1121–1218` passes `(IntakeRoot, Option<ConstructionOutput>, bool)` through binding, guard insertion and `tir/slot_layout.rs:701–722`.

#### Counter-explanation tested

The fields have distinct types but the Boolean means storage behind a member, not whether the target exists. Its meaning is repeated at construction, mutation and consumption.

#### Violated contract or cost

A wrong flag can make an inner slot inherit outer edges.

#### Root owner

Intake root representation shared by construction and layout.

#### Suggested correction

Use one named entry with explicit root, target and stored-member fields.

#### Fix scope and preserved invariants

Do not duplicate layout state, unwrap unknown targets or change visitation.

#### Required validation

Run intake schema, guarded and ordered layout checks.

#### Linked findings

None.

### AUD-0165-F04: Make replay and declaration state explicit

- State: `closed`
- Kind: `Style`
- Disposition: Candidate accepted. Remove the mutually dependent options without adding a second queue. Fixed and independently verified. The draft claims one replay row with exclusive states. Named declaration fields carry the original position and witness.

#### Evidence

`create_template_node.rs:1405–1416,1524` stores an index, two mutually dependent options and a child flag. `child_decorators.rs:560–580` declares an operand by four positions beside a named default.

#### Counter-explanation tested

These are private records, but construction and consumption are separated by suspension and state changes. The tuple admits combinations the replay loop rejects.

#### Violated contract or cost

Readers must reconstruct the live state and where a witness came from.

#### Root owner

Local replay intake and `PendingDeclaration::Operand`.

#### Suggested correction

Name the queue fields and use a local ready/pending representation for the mutually exclusive replay payload.

#### Fix scope and preserved invariants

Retain one value per authored position, structural-child identity and no additional copy.

#### Required validation

Exercise pending receiver, defaults and schedule parity.

#### Linked findings

None.

### AUD-0165-F05: Clarify segment traversal during guarded projection

- State: `rejected`
- Kind: `Style`
- Disposition: Every interval ends after its complete root group. Guard markers surround an atomic append. The loop body is the trailing unprojected range. One stable retain is simpler than a second interval representation.

#### Evidence

`tir/slot_composition/head_receiver.rs:300–340` advances a mutable position and range end inside `retain`.

#### Counter-explanation tested

The closure implements one stable in-place compaction. A bitmap would introduce an allocation.

#### Violated contract or cost

A repeated or missing end could apply one fill to unrelated roots.

#### Root owner

Guarded fill projection.

#### Suggested correction

Check the interval contract before changing the representation.

#### Fix scope and preserved invariants

Keep empty fill presence and independent loop body effects.

#### Required validation

Inspect all append sites and guarded projection controls.

#### Linked findings

None.

### AUD-0165-F06: Separate guard walk mutations from skip decisions

- State: `closed`
- Kind: `Style`
- Disposition: Candidate accepted. Make mutation order visible without changing the sets or traversal. Fixed and independently verified. Guard visits preserve the original short-circuit order. The insert and child opt-outs are named separately.

#### Evidence

`tir/slot_layout.rs:1187` combines visits, active recursion and suppression in one condition. `tir/wrapper_sets.rs:348` compares `fresh` and `skip_edges` to skip a boundary.

#### Counter-explanation tested

Short-circuiting is intentional, but whether a set was mutated determines which cleanup is legal. The two skip flags describe different owners.

#### Violated contract or cost

Reordering apparently equivalent conditions changes sibling and recursive visits.

#### Root owner

Named wrapper walk and insert edge attachment.

#### Suggested correction

Split the early returns in the same order and name the insert and child skip states distinctly.

#### Fix scope and preserved invariants

Preserve guarded siblings, unguarded dominance, control edges and fresh opt-out.

#### Required validation

Check slot layout, stored inserts and conditional wrappers.

#### Linked findings

None.

### AUD-0165-F07: Do not simulate a second parse for an inspected decorator

- State: `closed`
- Kind: `Style`
- Disposition: Candidate accepted. Keep validation on the actual operand cursor and reuse the retained value. Fixed and independently verified. The queue restores the actual end of the inspected operand, including through suspension. Required calls and trailing syntax still use the single declaration owner.

#### Evidence

`template_head_parser/child_decorators.rs:408–419,802–829` advances a re-opened cursor to the separator when the value already exists.

#### Counter-explanation tested

A complete structural operand was bounded earlier. The manufactured position nevertheless makes the later separator check look like a parse guarantee.

#### Violated contract or cost

Future changes can confuse actual syntax consumption with scheduled value validation.

#### Root owner

`PendingEdge::inspect` and declaration completion.

#### Suggested correction

Validate actual trailing syntax at inspection and distinguish scheduled prepared values from the syntax path.

#### Fix scope and preserved invariants

Keep one parse, authored failure order and retained numeric newline checks.

#### Required validation

Check malformed trailing tokens, pre-inspected child defaults and required-call ordering.

#### Linked findings

None.

### AUD-0165-F08: Distinguish the two retained scope roles

- State: `rejected`
- Kind: `Style`
- Disposition: The two resume operations already require distinct static types. Naming the holes again would introduce aliases without removing state or ambiguity at a use.

#### Evidence

`module_ast/scope_context.rs:828–862` uses `ScopeContext<()>` for a suspended lexical context and `ScopeContext<(), ()>` when a directive drops its numeric domain.

#### Counter-explanation tested

Each type already has a different resume operation and cannot be interchanged.

#### Violated contract or cost

The second missing owner is visible only through generic position at storage sites.

#### Root owner

Scope context ownership parameters.

#### Suggested correction

Consider naming these roles at storage sites without a second representation.

#### Fix scope and preserved invariants

Do not add compatibility aliases or create ownership cycles.

#### Required validation

Trace owners across both suspension paths.

#### Linked findings

None.

### AUD-0165-F09: Give nested contribution recording a local owner

- State: `rejected`
- Kind: `Style`
- Disposition: Waiting and ready children already share a single local operation. Extracting it would expand the parameter surface or invent a context solely to move one closure.

#### Evidence

`template_body_parser.rs:1354–1400` closes over scope, environment and structural flags while mutating contribution state in two completion paths.

#### Counter-explanation tested

Sharing the logic is right. The closure hides read dependencies while taking five positional arguments.

#### Violated contract or cost

It is difficult to compare pending and completed role handoff.

#### Root owner

`parse_nested_template` role recording.

#### Suggested correction

Use an existing parser owner and explicit inputs rather than a large mutating closure, if this does not enlarge the API.

#### Fix scope and preserved invariants

Keep body type validation and deferred argument mismatch timing.

#### Required validation

Compare pending and ready child routing tests.

#### Linked findings

None.

### AUD-0165-F10: Use consistent prose in retained operand failures

- State: `closed`
- Kind: `Style`
- Disposition: Candidate accepted. Limit corrections to the changed prose. Fixed and independently verified. The retained bounds and owner messages use the correct article. Changed comments use straight apostrophes.

#### Evidence

`template_head_parser/core_directives.rs:420,435` starts two internal failures with “An retained”. Changed comments in `statements/collections.rs` and `tir/wrapper_sets.rs` use typographic apostrophes.

#### Counter-explanation tested

These strings are internal rather than language messages. They still appear in failure reports and the style rule applies to new prose.

#### Violated contract or cost

Incorrect articles distract from the actual missing bound or owner.

#### Root owner

Retained operand and changed wrapper comments.

#### Suggested correction

Correct the articles and use straight apostrophes.

#### Fix scope and preserved invariants

Keep failure categories and the cause text.

#### Required validation

Inspect the changed strings and run formatting checks.

#### Linked findings

None.

## Checked and clean

The runtime handoff result names the dispatch route. Plan root iteration removes repeated walks. Sorted-prefix overlay lookup explains the ordering guarantee. The ordered tests now expose their distinct contracts.

## Limitations

Changed code and adjacent types. No branch-wide restyle or rewriting old relocated tests.

## Verification

Independent review checked the original witness, changed owner and consumers. Focused Rust and template checks passed, as did `just validate` and `just test-honesty-audit`. This is feature-branch evidence, not release qualification. Independent replay included the declaration suspension, ordering and whole-operand checks and layout tests.
