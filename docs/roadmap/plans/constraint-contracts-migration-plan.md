# Constraint contracts in callable heads and statements

**Goal:** Replace the two implemented numeric constraint directives and the planned non-suspension directive with `must CONTRACT`. Deliver explicit callable and trait requirements, retain callback contracts for closure delivery and separate arithmetic mode selection from mandatory proof.

**Contract:** [Constraint contracts and structured comments](../../constraint-and-structured-comments-design.md), sections 1-5, owns the proposed replacement syntax and semantics. Section 7 is research only. The existing [constraints reference](../../docs/directives/constraints.mtf) and [numeric backend contract](../../developer-docs/numeric-backend-contract/numeric-backend-contract.mtf) own the unchanged proof and arithmetic policies.

| Status | Current slice | Blockers | Next action |
| --- | --- | --- | --- |
| Queued | Activation pending | Delivered coordinated syntax, unified Custom Types, shared frontend preparation and remaining const-function integration | Verify current owners and migrate the existing constraint verifier's inputs |

## Prerequisites and scope

Consume one delivered retained callable-head grammar (functions, methods, generics, nested callback slots, trait requirements and restricted foreign signatures), ordinary statement scopes, exact numeric operation semantics and stable typed signature/publication machinery. Consume existing constraint evidence, private failure convergence and canonical call summaries. Follow AGENTS.md and the routed language, compiler, data-layout, testing and validation authorities.

This plan precedes closure execution, fast Core Math, official foreign trust expansion and Channels. It does not implement closure invocation, Channels, a scheduler, a new effect analysis, user-defined constraint declarations, whole-proof predicates or a solver. Non-suspension syntax and name protection are part of the accepted surface. Verification of that guarantee requires the shared suspension proof producer delivered by the closure/Channels work. Do not make an unavailable proof silently succeed or install a permanent placeholder effect system.

Keep `$fast_math` and all other remaining dollar modifiers in their current positions. The new `must` form is not a behaviour modifier. Keep Alpha conformance and incompatibility unchanged at this earlier checkpoint only. The structural migration removes claims, markers and negative declarations, retaining the same execution guarantees. Keep guarantee checking independent of the claim syntax so structural demands can supply the selected method and requirement directly. Do not reopen generic limits, generic inference, runtime/const boundaries, memory rules or external trust.

## 1. Activation inventory

- [ ] Record the actual integrated revision, validation results and current file/owner names locally. Read the permanent contracts and the proposed changes together. Identify current required/proven evidence, the fast-mode consumer, callable signature representation, explicit trait conformance, generated/imported summary publication and source attachments.
- [ ] Inventory source fixtures, Rust-authored Moth, test manifests, examples, packages, docs, highlighting/editor grammar and generated snippets for the removed spellings. Separate history, intentional rejection controls and embedded text. Map every migrated assertion to an existing primary owner.
- [ ] Establish focused baseline cases for ordinary/fast semantics, recovery, folded fast-use, statically skipped code, generic instances, cross-module callers and unknown/trusted foreign evidence. Record the current target support matrix. Preserve any documented existing discrepancy as a separate issue rather than weakening a gate.
- [ ] Verify the delivered declaration parser, ordinary conformance and nested callback grammar. Identify the exact signature owner to extend. Do not rerun the earlier syntax migration or implement a second scanner.

## 2. Separate syntax, mode and obligations

These are inspected pre-cutover locators. Use the corresponding integrated owners rather than recreating modules.

| Existing responsibility | Starting locator |
| --- | --- |
| Source modifiers and their operand/attachment rules | `src/compiler_frontend/style_directives/{specs,builtins,source}.rs` |
| Retained callable/callback heads and requirements | `src/compiler_frontend/declaration_syntax/signature_members.rs`, `headers/trait_headers.rs` |
| Header/root and statement attachment | `headers/file_parser.rs`, `ast/statements/body_dispatch.rs` |
| Exact protected names | `headers/binding_environment/visible_names.rs` and local name/collision owners |
| Resolved signatures and receiver evidence | `ast/module_ast/environment/function_signatures.rs`, existing trait/evidence owners |
| Public canonical requirements | `public_interface/model.rs`, interface projection/import/rebinding and generic materialisation owners |
| Authored boundaries and fast witnesses | `ast/mod.rs`, AST-to-HIR constraint evidence and existing side tables |
| Mandatory verification and convergence | `hir/constraint_facts/analysis.rs`, `hir/constraint_verification.rs`, `module_compilation/generated/constraint_convergence.rs` |

- [ ] Add one exact compiler-owned classifier for the three named constraints. Integrate collision protection with the semantic name owners, including declarations, aliases, imports and applicable local/foreign-source names. Leave the shared lexical reserved words and MON name policy unchanged. Reject builtin constraints in type, value, generic-limit and trait-conformance positions with the correct kind of diagnostic.
- [ ] Extend the retained head owner to parse the contiguous `must NAME` prefix at each callable depth. Store canonical required constraint identities and the authored spans in the head/contract owner, not as fabricated parameters, pseudo-types or expression nodes. Preserve commas, result slots, defaults, closure binders, return/implementation delimiters and nested boundaries. A constraint-only head is nonempty.
- [ ] Extend the trait shell to accept trait-wide prefix requirements. Retain one set of requirements and its diagnostic provenance. Derive the effective per-method union rather than maintaining two independent copies of that fact. Reject a constraint-only trait, duplicates at the same level and use of unsupported trait/constraint kinds.
- [ ] Extend the existing source-prefix attachment walk for a statement's `must NAME` line. A contiguous run can combine dollar modifiers and constraint lines on the same target, without making constraints entries in the style-directive registry. Preserve comments, blank-line/EOF boundaries, same-line dollar modifier rules and independent region header/body reach. Do not add a second attachment walk. A function's constraints must occur in its head.
- [ ] Separate lexical fast-mode selection from the required guarantees in the existing scope/AST inputs. Reuse the small inherited state and authored evidence. Only fast mode can select an operation's arithmetic semantics. Remove the old `$safe_math` and `$infallible` recognition, operand/attachment branches and old planned `$no_suspend` syntax. Keep `$fast_math` on its existing targets and no other arithmetic changes.
- [ ] Migrate all active parser/semantic consumers together. Reject old spellings and invalid placement through ordinary current-grammar diagnostics. Head-only foreign signatures do not gain authority to assert effect evidence. Compile-time callable/statement exclusions remain.

## 3. Consume contracts in the existing proof owners

- [ ] Feed callable-head constraints and statement obligations into the existing AST/HIR verification boundary with exact authored spans. Preserve the full statement reach, folded/dead selected-fast evidence, active branch and failure-lane policy, bounded diagnostics, per-concrete generic checking and profile-independent operation selection. Reuse current proof logic instead of recreating it from the spelling.
- [ ] Extend the current resolved trait requirement and conformance evidence. Exact shape checking remains with the existing trait owner. Discharge required execution constraints against the final selected implementation's settled effects, even when its own head does not repeat the constraint. Trait-wide guarantees cover only the directly declared requirements.
- [ ] Establish the proof dependency and publication boundary explicitly. A claimed conformance or callback contract is not a settled absence fact. A provisional/failing method or generated instance cannot justify a consumer or leave a successful public interface. Use the existing compiler transaction and call-summary convergence, resolving local/generated/imported targets through their canonical identities. Keep ordinary recursion analysis and conservatively handle unavailable effects. Do not rely on a declaration to prove itself or add a separate effect graph.
- [ ] Verify uncalled concrete conformances as mandatory validation. Preserve the current generic materialisation boundary: validate declared requirements on each relevant concrete instance before publishing or consuming settled evidence, without enumerating every possible generic argument. Retained generic obligations are not universally proven summaries. A symbolic trait requirement may be used conditionally during template validation, but its actual evidence must be verified for the selected instance.
- [ ] Retain declared guarantee requirements on resolved callable/callback/trait contracts and stable public interfaces. Reuse existing canonical equality, fingerprint, substitution, import/re-export and generated-sidecar owners. Requirements belong to signature metadata and actual effects to the existing summary. Avoid widening common expression/token rows, copying full signatures or introducing another fingerprint domain.
- [ ] Extend nested signature compatibility at the shared contract owner. A supplied callback must guarantee at least the receiver's required properties. For callback inputs reverse the obligation direction recursively. Trait implementations must accept every callback allowed by their requirement. Ordinary access/types, error/Never, names/defaults and retention rules stay unchanged.
- [ ] When callback execution or suspension proof is not yet delivered, keep the precise capability boundary. Retain valid nested syntax and contracts through the real available parser and signature consumers. Do not synthesise executable closure summaries, accept unknown facts, or claim runtime support from parsing. The closure delivery owns contextual body checking, admission/forwarding/replacement, invocation and the shared suspension producer; it consumes these head requirements. Channels extends that producer to real operations and joins.
- [ ] Preserve exact external trust policy. Neither a user annotation, package name, solver claim nor source wrapper proves an unknown foreign absence. The official trust and Core Math work consumes the same verifier and evidence.

## 4. Acceptance and migration matrix

Use the existing constraint fixtures and subsystem tests as primary owners. Migrate by semantic intent, not broad textual replacement. Keep cases that intentionally check removed grammar distinct from semantic negatives.

| Contract | Required coverage |
| --- | --- |
| Exact names | Reject exact-name redeclaration, import/alias collision, wrong contract kind and unknown constraint. Reject user-authored constraint declarations and application syntax outside the builtin set until their separate design is delivered. Accept lower/Pascal/leading-underscore alternatives and equivalent MON labels/schema names. No new lexical reservations. |
| Callable heads | Functions/methods/generics, constraint-only heads, optional trailing comma, nested callback heads and closure literals, malformed comma/arrow/colon, duplicate and wrong placement. Retired prefix callable and dollar constraint forms reject. |
| Prefix statements | Single assignment, complete return, loop and branch headers/bodies, plain scope, entry statements, multiple constraints, independent stacked fast mode/region; blank-line/dangling/unsuitable targets reject. Preserve true existing runtime fragment eligibility. |
| Numeric semantics | Checked overflow and recovery, trap-free wrapping add, possible fast trap, Dec unaffected, range guard, compound write-back, selected folded fast witness and static branch/handler evidence. Both profiles agree. |
| NOT_FAIL | Local recovery can qualify, escaping error and reachable semantic trap cannot. Explicit Error! keeps its ABI and required call handling. Divergence alone is not failure. Unknown foreign facts do not pass. |
| Trait contracts | Trait-wide plus per-method union, every method checked, Alpha claims and markers retained only until structural matching and constraint-only trait rejected. Implicitly proven method satisfies; unsafe method fails even when unused. Unrelated methods and nested callback slots do not inherit a trait-wide constraint. |
| Generics and publication | A valid concrete instance passes and a bad instance rejects before consumption/publication. Uninstantiated template is not proof. Local/imported/re-exported evidence, canonical nested contract equality, changed requirement and changed implementation evidence invalidate the proper consumers. |
| Callbacks | Parser/contract tests now, executable tests at closure delivery. Stronger offered guarantee accepted, weaker rejected, nested callback input direction tested, unannotated proven body accepted, replacement/forwarding require evidence, formation not invocation, no fast-mode leak, explicit error handling unchanged. |
| Suspension | Reserved exact name and retained grammar, capability diagnostic until proof is delivered. At delivery test ordinary proven helper, recursive closed component, unknown foreign effect, actual wait and implicit join; no unsupported statement-level variant. |

## 5. Documentation and downstream handoff

At activation replace obsolete grammar and examples in the canonical constraints, directives, callable, traits, closures, Channels and comments/naming references and their Basic companions. Move `$fast_math` terminology from constraint to behaviour modifier without changing arithmetic policy. Update the cheatsheet, compiler design (retained heads, AST/HIR evidence, canonical interface and summary convergence), developer language routing, numeric backend and error/cast references, public API references, external binding/trust docs and progress matrix. Use `NOT_FAIL` and `NOT_USE_FAST_MATH` in executable listings only when the migration is supported. Preserve status honesty for callbacks and suspension.

Inspect the later plans and living package programmes for stale source syntax and duplicate parser/proof responsibilities. The closure work consumes declared nested constraints and delivers actual invocation checking and non-suspension evidence. Channels consumes the established proof, extending it to real waits and joins. Fast Core Math and official foreign-binding trust consume the same underlying hazard facts, not an alternate constraint system. Reusable generics, later memory work and tooling consume the completed contracts. Keep current proof-budget and whole-proof research inactive. The [verified constraints research](../../verified-constraints-proposal.md) owns the later named, importable specification direction. Consume no future proof grammar or machinery in this migration.

Do not edit historical evidence into new syntax and do not rewrite the in-flight coordinated cutover. Use the live post-cutover corpus ledger to remove old syntax and obsolete parser/metadata paths. Update the permanent authorities before retiring this plan.

## 6. Validation and closeout

- [ ] Run focused lexical/MON name-policy tests, retained signature/header/body tests, trait/conformance and constraint-summary tests, imported/generated/public interface controls, affected integration cases on supported targets and precise target rejections. Assert meaningful counts, values, diagnostic reasons and authored sites. Keep callback execution gated where unavailable.
- [ ] Rebuild the documentation with the current compiler and inspect changed output. Verify editor/highlighter behaviour for Moth only and preserve other host profiles.
- [ ] Measure representative ordinary source and constrained/generic/trait-heavy workloads under matched settings. Ordinary functions need no extra proof walk or heap list for empty requirements. Reuse compact records and existing work counters; check retained bytes, repeated parsing and summary convergence.
- [ ] Run the relevant integration gate and full validation on the final tree before main, plus affected feature lanes, following the repository validation guide. Record actual commands/results and unrun gates.
- [ ] Review the cumulative diff using the Slice review and request independent correctness/architecture review of proof admission, convergence, generic and nested compatibility. Remove obsolete source modifier kinds, duplicate paths and fixtures while retaining every semantic assertion. Record any justified stage/diagnostic changes, update progress, index and affected audit staleness. Retire the plan and its roadmap entry in the completion commit.

**Completion:** one current source grammar; unchanged numeric/fast/recovery semantics; implemented mandatory numeric constraints on heads and statements; verified concrete trait requirements; public and nested receiving contracts retained consistently; exact semantic reservations; honest closure/suspension capability boundaries. No package proof extension or general solver is delivered.
