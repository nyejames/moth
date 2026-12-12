# First-party Core and Builder package programme

## Purpose

Build a useful batteries-included set of first-party Moth packages, starting with JavaScript
implementations while the compiler diagnostics and data-layout work continues.

The programme completes the common gaps in existing Core and Builder packages before adding broad new
surface area. It also establishes package terminology, implementation boundaries, progress tracking
and validation rules that keep later package work consistent.

This is a coordinating implementation plan. It is not a package API authority. Accepted package
semantics live under `docs/docs/packages/**` and in the relevant compiler or build-system
authority. This file records sequencing, implementation knowledge and links to the living package
plans under this directory.

## Current-state capsule

```text
STATUS: paused under the main roadmap
CURRENT_SLICE: `@builder/web/graphics` is scaffolded with its README plan. Fixed `U32`/`F32` slots, flat `U32` constants and error-code exports are delivered while the remaining prerequisite binding designs await user review. Delivered Math and Time work remains complete
BLOCKERS: result-slot/Core const-eval-dependent slices retain their capability gates; shared numeric/ABI/expression changes require coordination with their serial compiler owners
NEXT_ACTION: when the roadmap resumes the programme, refresh the intended package's living plan and run the package gate for an eligible slice
```

Record the active revision, worktree state and validation baseline in untracked working notes when a
phase starts. Do not pin a moving programme to a baseline commit in this file.

The pre-checkpoint hardening slice for the five shipped `@core/text` functions is delivered:
exact-output coverage for the existing behaviour and an allocation-free `length` scan. It added no
package API, no result-slot or const-eval capability and no new compiler surface. The programme's
own Phase 2 (`@core/text` v1) has not started, and its capability prerequisites remain unchanged.

## Roadmap position and lifecycle

The main roadmap controls when package work resumes. After resumption, each package uses the compiler
capabilities its slice needs. The standalone MON codec, exact numeric types, dense HIR,
native result channels and trusted Core evaluation are delivered. Check the adopted revision
for target coverage. The coordinated syntax migration changes Moth and MON
collection grammar together and supplies braced callable heads, ordinary
closure bodies and hard category naming. Package source and annotations move
with that compiler cutover. Ordinary Moth constants use `snake_case`, including
the Math names `pi`, `tau`, `e`, `sqrt_2`, `ln_2` and `ln_10`, without uppercase
compatibility aliases. Foreign implementation names retain host-language casing.

Use ordinary values and named functions for package APIs that can express their contract today.
A package that needs a Moth callback waits for the relevant scoped or owner-retained form of
Closures V1. Shared full-body closure syntax does not deliver capture, retention,
non-suspension proof or a foreign callback ABI. A host event source also needs
an adapter with a registration lifetime and teardown.
Numeric-sensitive slices coordinate with the shared numeric and binding owners.

The exact numeric API cutover is delivered: registrations consume exact scalar
identities, I32 counts/indices, U32 error codes and F64 default-language float
contracts. Older package validation and profile-era evidence below retain their
historical checkpoint meaning, not a fresh validation claim.

The main roadmap links only this umbrella plan. Package-specific plans live in
`docs/roadmap/plans/packages/` and are linked from the tracker in this file. Built-in `@builder/web/*`
packages are the exception: each keeps its living implementation memory in a `README.md` beside
its package files under `packages/builder/web/`, so package-local
planning stays out of the global roadmap.

Files in this directory are a deliberate exception to the normal short-lived plan lifecycle:

- the umbrella and package plans may link to one another
- package plans remain as living implementation companions after one version is complete
- completed checklists should be removed or compressed
- durable rationale, quirks, blockers and likely next work should remain
- canonical package documentation remains the semantic authority
- package plans must not become historical changelogs or duplicate the public reference

## Required authorities

Read these from the active worktree before changing package code:

- `AGENTS.md`
- `docs/compiler-design-overview.md`, especially binding-backed symbols, numeric ownership, HIR call targets, link facts and target-contract validation
- `docs/build-system-design.md`, especially selected builder capabilities, package classification,
  Core and Builder package availability, exact semantic compatibility and external JavaScript emission
- `docs/docs/packages/` and the canonical numeric/cast/Error references
- `docs/docs/progress/@entry.moth`
- `docs/docs/progress/packages-and-builders/@entry.moth`
- `docs/developer-docs/style-guide/style-guide.mtf`
- `docs/developer-docs/style-guide/testing.mtf`
- `docs/developer-docs/style-guide/validation.mtf`
- the project code-review guide supplied for package audits
- `docs/roadmap/roadmap.md`
- `index.md` as a locator only

Preserve the package dependency declaration, alias, resolver and separate graph
boundaries in the build authority. This programme does not implement the later
package-manager work.

The accepted collection sorting plan lives at
`docs/roadmap/plans/packages/core-collections-sorting.md`. Treat that plan as the specialised
implementation companion for sorting and do not reconstruct its contract from this umbrella.

The compiler-owned native result-slot and Core constant-evaluation checkpoints are hard prerequisites
before the first Text implementation phase. Native result slots are merged. Core constant evaluation
is delivered. Package work consumes that compiler capability
and its canonical documentation rather than preserving
transient shapes from a short-lived plan file.

## Scope

This programme owns:

- a narrow audit and hardening pass over existing first-party package foundations
- useful v1 completion work for existing Core packages
- deeper expansion of `@builder/web/canvas`
- `@builder/web/graphics` WebGL2 package design, binding prerequisites and implementation
- `@core/html` building blocks and `@core/css` inline styles for templates
- one newly accepted Core package, `@core/json`, after its own design checkpoint
- JavaScript runtime implementations plus compiler-owned Rust semantic functions for Core constant
  evaluation where the delivered evaluator contract permits them
- living package implementation plans created when each package becomes active
- package and project-builder progress tracking
- integration-first regression coverage for package behaviour
- an automated first-party no-third-party-dependencies validation rule

## Non-goals

This programme does not own:

- project dependency declarations
- package aliases
- resolver or catalogue design
- package acquisition, registries, fetching, version solving, lockfiles or publishing
- transitive dependency policy
- generic binding-backed functions as a general feature
- the shared exact numeric type or external ABI migration
- Wasm or native implementation of every package
- async, task or event-loop language design
- exhaustive copies of JavaScript or Web Platform APIs
- a new package origin or package importance tier
- a Core cryptography package or cryptography package examples
- broad compiler diagnostic or source-layout refactors
- compatibility wrappers around stale shared compiler shapes
- automatic binding observation, subscriptions or event delivery as an effect of forming a closure

## Confirmed package model

Package origin and implementation backing remain independent.

Accepted origins used by current or already-designed work are:

- `Core` for compiler-owned batteries-included packages
- `Builder` for packages supplied by the selected project builder
- `ProjectLocal` for project-owned package surfaces
- `Dependency` for the future dependency-package role owned by later package-system work

Accepted backing kinds are:

- `MothSource`
- `ExternalBinding`

`Standard` has no accepted role. `PackageOrigin` no longer includes a Standard variant. Core is the
single first-party batteries-included family.

Prelude is visibility policy, not an origin or backing. Bare `io` is a prelude alias to `@core/io`.
The package and its metadata remain `@core/io`.

Use precise terminology:

- say **binding-backed package** for a package implemented outside Moth source
- say **dependency package** for a future separately acquired Moth package
- name the origin when it matters, such as Core or Builder
- use `external package` only when referring to an existing Rust owner whose exact name has not yet
  been safely changed

Do not perform a broad code rename only to clean up wording while diagnostics work is active.

## API and portability rules

### Moth semantics first

Design each public package contract in Moth terms before choosing its JavaScript lowering.

Core package behaviour must be backend-neutral. JavaScript is a supported backend, but it does not
define Core semantics. Deterministic domains such as text, time, dates, parsing and structured data
must produce aligned observable behaviour across backends.

A package may permit backend-local implementation identity where that identity is not part of the
contract. Random generators may use different algorithms in the first JavaScript and future backend
implementations unless a specific reproducible sequence is explicitly promised. Bounds, result
domains, fallibility and other observable rules still need one portable contract.

`@builder/web/*` packages may expose genuine Web Platform concepts. They should still present a curated Moth
surface rather than mechanically clone every JavaScript method.

### Numeric checkpoint coordination

Ordinary default-language APIs now use I32 counts/indices, U32 unsigned
contracts and F64 binary-float contracts. Core Math is F64-only. Preserve
foreign signatures that already declare exact widths. A foreign ABI carrier
does not redefine the Moth semantic type. The accepted annotated JavaScript
subset is I32/I64/U32/U64/F32/F64, not all eleven language numeric types.

Package constants, Core folding and runtime conversion consume exact numeric
identities with no semantic profile selection. Reuse shared direct rounding,
range, overflow and external finite-result validation rather than introducing
package-local numeric policy. D15 keeps equal operand types and the smallest
supported mixed domain without I32/F32 floors. Check results at the selected
integer width and complete F16 rounding/finiteness at each operation, not
merely at storage. Plain cast has an immediate concrete destination and
resolves its source independently.

Safety-catch eligibility is not a failure summary. Authored arithmetic/casts
and same-level multi-call expressions may qualify without producing Error.
Argument-nested calls do not inflate that count. Fatal integrity guards
remain fatal unless their documented builtin Error! boundary provides a route.

Byte remains distinct without arithmetic and Dec retains exact scale
semantics. Wasm scalar support does not imply a Dec runtime, collection
runtime or lowering for every Core host function. Numeric migration adds
no Wasm capabilities.

Error.code already uses U32. Preserve code values, messages and the shared
constructor/helper representation, including codes above I32::MAX. Explicit
conversion from other typed integers remains required. Rust diagnostic
identifiers and the MON Rust error-code enum remain unchanged.

A parallel package slice touching these shared owners coordinates its boundary
and adopts the completed migration. It does not create a temporary cast adapter,
private numeric evaluator or signed-error compatibility lane. Byte operations
beyond the accepted primitive are not designed here. A Core package for bitwise
or byte operations remains undecided rather than an implied programme commitment.

Later generics and type-parametric Core binding work gives each reusable parameter one explicit
limit at every visibility. Use `Item = ANY` when the contract needs no operations, a closed numeric
family for numeric capabilities or a visible trait for its requirements. That work also forwards
an already concrete expected type into a nested generic call. Use the canonical operator table,
including fixed-integer `/ -> F64`, binary-float `//` rejection, unsigned/Byte negation rejection
and Dec scale, integer-mixing and `I32` exponent exceptions. Keep body-inferred
capabilities, operator overloading and conditional error signatures outside that work.

### Final shape or defer

Current external signature or language limits must not force a temporary public API.
The syntax migration reserves `when` for readiness arms and keeps `on` and `select` available.
The reusable generics migration releases `type`. Use these milestones when checking package
names and named arguments against the compiler.

When the correct package contract needs a value shape that Moth or the binding boundary cannot
represent yet:

1. document the intended requirement and blocker
2. keep the operation out of the public package
3. update the package progress row with the useful deferred extension
4. resume after the required language or ABI capability is stable

Do not disguise collections, maps, records or generic values behind awkward opaque handles merely to
ship a JavaScript implementation. Do not turn this rule into permission for a broad generic-external
function project.

### Implementation form

Portable Core packages keep semantic registration in the existing Core package owners. Their
JavaScript implementations stay in the JavaScript package-binding or runtime path.

The compiler-owned Core constant evaluator can use small Rust semantic
implementations owned by deterministic Core packages. Those Rust functions and runtime
lowerings implement one Moth contract. They are not a second public package, a backend fallback or
permission to execute JavaScript at compile time. Reuse the delivered typed evaluator owner instead
of creating package-local callback registries.

Web Builder packages may use self-contained annotated JavaScript assets when they model real host
bindings, as `@builder/web/canvas` does.

Do not move Core APIs into annotated JavaScript merely because JavaScript is currently their only
implementation. Do not introduce a common abstraction over both forms until real repeated code
proves that it reduces complexity.

### Completion target

A package slice aims for useful v1 completeness, not API exhaustiveness.

A package is complete for its current slice when:

- ordinary programs can perform the common tasks in its accepted scope
- obvious high-value gaps and asymmetric operations are closed
- semantics, fallibility and portability are explicit
- the JavaScript path is lean and emits only reachable helpers or assets
- integration coverage protects the public contracts
- canonical docs describe the implemented surface
- the packages and builders progress matrix records the best known next extensions
- remaining additions no longer block common use and move to later work

`@builder/web/canvas` is the deliberate exception to the narrow-completion bias. It may grow further because
visual and animation-heavy programs are useful Moth compiler, runtime and language stress tests.

## First-party dependency policy

First-party Moth packages have zero third-party runtime dependencies.

Allowed implementation inputs are:

- handwritten Moth-owned source
- compiler and runtime primitives owned by this repository
- another accepted first-party package when that dependency is architecturally appropriate
- stable built-in facilities of the selected backend environment
- Web Platform facilities for packages whose Builder contract explicitly requires the web

Examples of acceptable JavaScript facilities include ECMAScript `Math`, `JSON`, `Date`, typed arrays
and language built-ins available in the package's declared runtime environment.

Forbidden inputs include:

- npm or another third-party package-manager dependency
- hidden transitive runtime dependencies
- third-party lockfiles or manifests for first-party package implementations
- copied or vendored third-party libraries
- external bare-module imports that are not explicit Moth-owned runtime modules
- bundled third-party polyfills

Small compatibility code may be handwritten and owned by Moth when the package contract justifies it.
Do not copy an external implementation into the repository to evade this rule.

Users may create their own binding-backed packages. Future dependency packages may implement the same
capability in Moth after the needed language primitives exist. The first-party validation rule must
not prohibit those future user-owned mechanisms.

Phase 0 adds one focused validation owner to `just validate`. It must:

- inspect only first-party package and runtime implementation roots
- reject package-manager manifests and lockfiles within those roots
- reuse the HTML JS parser scanner rather than a second lexer or repository-wide substring scan
- reject unapproved JavaScript module-loading forms other than a named static import of a
  registered runtime module, within the lexical ECMAScript and `require` forms the scanner
  classifies; host-driven script loading is out of scope by decision, recorded in Phase 0 below
- report invalid named imports or unsupported import forms from a registered runtime module as a
  distinct rule
- use one explicit allowlist for Moth-owned runtime modules where imports are required
- reject known vendored dependency roots
- include positive and negative tests

## Merge isolation and branch policy

Use one dedicated long-lived worktree for this programme.

At the start of each package and after every major package phase:

1. inspect current `main`
2. inspect active shared numeric/ABI and diagnostics branches where their work affects the package
3. sync a published stable checkpoint when it changes shared shapes relevant to package work
4. resolve the migration before more package code is added
5. run the complete phase gate after the sync

Do not sync midway through a bounded phase unless the phase is blocked.

While shared numeric, diagnostics and source-data-layout work is active, prefer changes in:

- `src/builder_surface/core_packages/`
- `src/backends/js/package_bindings/`
- `src/projects/html_project/binding_packages/`
- package-local runtime assets
- `packages/` source-backed first-party packages
- focused tests under `tests/cases/`
- package documentation and the package progress matrix

Small additive wiring through existing extension points is allowed. Shared
numeric/binding migrations still need coordination even when their registration
callers are inside one of these directories.

Avoid independently changing:

- shared diagnostic payloads, descriptors, rendering or storage
- source and path identity ownership
- the general external-package representation or numeric type/profile policy
- HIR call representation
- frontend stage ownership
- build graph construction
- general target-validation architecture

This boundary may be superseded after a stable shared shape lands. Adopt the new shape directly.
Never preserve obsolete types through adapters just to avoid touching the package branch.

Create a separate package branch only when one package becomes unusually invasive. The default is one
programme worktree with independently auditable phase commits.

## Per-package activation workflow

Before package implementation starts:

1. audit its current public API, implementation, tests and documentation
2. list the common missing operations and known later extensions
3. identify portability, fallibility, memory, ABI and target questions
4. settle the current v1 scope with the user
5. create or refresh its living plan under this directory
6. update this tracker and the packages and builders progress matrix with the accepted target
7. implement one bounded phase at a time
8. run the mandatory phase gate
9. compress completed phase details while preserving durable implementation knowledge

A simple package may need a short design checkpoint. `@core/io` required a substantial scope and
prelude review, now recorded in [core-io.md](./core-io.md).

## Living package plan structure

Each package plan uses this compact structure:

1. **Role and authority**
2. **Current surface**
3. **Implementation notes**
4. **Design rationale worth preserving**
5. **Current work**
6. **Known gaps and next extensions**
7. **Longer-term candidates**
8. **Previous blockers and rejected approaches**
9. **Validation and integration coverage**
10. **History**

The history records major completed versions or refactors only. It is not a phase-by-phase changelog.

Create a package plan only when that package is activated. Do not add speculative placeholder files.
Built-in `@builder/web/*` packages use their package `README.md` with the same purpose. It may also hold
clearly labelled tentative ideas and investigation questions, and it stays a concise handover
document rather than a changelog.

## Mandatory phase gate

Every code-bearing phase ends with all of the following.

### Correctness and contract audit

- compare implementation with canonical package docs and the active package plan
- verify fallibility, access, alias and return contracts
- verify Core semantics do not inherit accidental JavaScript behaviour
- verify exact numeric identities, fixed-width conversions and U32 runtime errors use shared owners after the numeric checkpoint
- verify target validation rejects unsupported reachable use before lowering
- verify package availability and prelude policy did not drift
- verify every changed public contract has one clear primary test owner

### Integration coverage threshold

The gate fails unless:

- every new or changed user-visible contract family has a primary integration case
- every newly public function is exercised end to end by the close of the package's current v1 slice
- the package owns at least one rich integration scenario that combines several operations with
  ordinary Moth semantics
- rich scenarios use relevant collections, options or results, templates, control flow, mutation,
  namespace binding or module boundaries rather than calling helpers in isolation
- every fallible surface has a success path and a meaningful failure or recovery path
- portability-sensitive edge cases have explicit regression coverage
- another backend reuses the same integration input when semantic parity becomes available
- unit tests protect only hidden invariants that integration output cannot inspect
- redundant one-function-per-fixture cases are removed when a richer scenario owns the same contract

Use runtime-output assertions for runtime behaviour. Use artifact assertions only when helper
reachability, imports or generated structure are themselves contractual.

### Code-quality audit

Apply the project style guide and code-review guide. Check for:

- duplicated registration or helper logic
- abstractions introduced before a second real use
- package-local files that now own unrelated concepts
- stale compatibility paths
- unnecessary allocation or emitted JavaScript
- helpers emitted when unreachable
- unclear WHAT and WHY comments
- tests coupled to implementation details
- avoidable line count or indirection

Fix findings before the next phase or record a deliberate, bounded deferral.

### Merge-isolation audit

Inspect the phase diff for unnecessary changes to diagnostics, source identity, HIR, Stage 0 and
shared package machinery. Sync stable upstream shape changes at this boundary. Remove compatibility
adapters made obsolete by the sync.

### Validation

Run at minimum:

```bash
cargo fmt --all
cargo run --quiet -- tests --audit
just validate
```

Also run focused package integration cases and JavaScript artifact checks required by the package
plan.

### Documentation and tracking closeout

- update canonical package docs for accepted behaviour
- update `docs/docs/progress/packages-and-builders/@entry.moth`
- update the compiler progress matrix only for compiler or backend status
- update this tracker
- retain useful blockers and next extensions in the living package plan
- keep implementation logs in Git history rather than growing the plan

No later phase starts while a gate finding is unresolved or unrecorded.

## Programme tracker

The order below is the default. Adjacent items may move when current `main` makes another package
materially safer to implement. Record the reason in the tracker rather than silently reordering work.

| Order | Work item | Living plan | Current state | High-level v1 target |
|---|---|---|---|---|
| 0 | Package foundations | this plan | Implementation merged. The main roadmap owns resumption and each slice retains its capability gates | Remove speculative package kinds, enforce terminology and add the first-party dependency guard |
| 1 | `@core/text` | [core-text.md](./core-text.md) | v1 designed and queued with native result slots and core constant evaluation available; pre-checkpoint hardening of the five shipped functions delivered | Add scalar-aware inspection and slicing, exact location/counting, Unicode-whitespace trimming and literal replacement without temporary ABI-shaped APIs |
| 2 | `@core/random` | `core-random.md` | TODO: create when activated | Complete common scalar random generation and specify portable observable rules while allowing unpromised generator identity to differ by backend |
| 3 | `@core/math` | [core-math.md](./core-math.md) | Activated ahead of order 2 because its existing surface needs no new compiler capability; current-surface coverage, registration cleanup and the accepted scalar expansion with its published numerical contract are delivered; F64-only exact migration pending | Preserve all six constants, thirty-one helpers, their mathematical contracts and shared finite-result boundaries |
| 4 | `@core/time` | [core-time.md](./core-time.md) | v1 delivered: the semantic contract is published, the four defects it exposed are corrected and the accepted Duration and Timestamp arithmetic is registered and covered | Complete the common Duration, TimeMark and Timestamp slice, then stop before an unreviewed civil-time or time-zone design |
| 5 | `@builder/web/canvas` | [canvas README](../../../../packages/builder/web/canvas/README.md) | README seeded from accepted direction and the deferred notes formerly in `canvas.js`; expansion not started | Expand drawing, state, path, transform, text, image and pixel workflows deeply enough to support substantial visual stress-test programs |
| 5a | `@core/html` and `@core/css` | [Design baseline](#html-and-css-templates) | Design review only | Compose HTML elements and inline styles through ordinary MothSource templates |
| 5b | `@builder/web/graphics` | [graphics README](../../../../packages/builder/web/graphics/README.md) | Scaffolded: registered with no public symbols, canonical page and progress row added. Fixed `U32`/`F32` scalar slots, flat named `U32` constants and compiler-owned error-code exports are delivered. Cross-package opaque types, nested annotated paths and bulk collection/data mapping still await user design review | A WebGL2 renderer written directly against `graphics.gl`, through textured, indexed and instanced drawing, without placeholder APIs |
| 6 | `@core/io` | [core-io.md](./core-io.md) | Scope review accepted and Phase 1 snapshot input hardening complete; Phase 2 candidates await user selection | Add portable snapshot input, then an ordered queue only where its final value shape crosses the binding boundary |
| 7 | `@core/collections` | `core-collections.md` | TODO: create when activated | Audit common non-sorting gaps and integrate specialised collection work without duplicating its accepted contracts |
| 7a | Collection sorting | [core-collections-sorting.md](./core-collections-sorting.md) | Accepted and queued behind mixed-backend prerequisites | Preserve stable-by-default sort and consume delivered fixed numeric/Byte ordering and compact layouts |
| 8 | `@core/json` | `core-json.md` | Accepted package, TODO: design when activated | Design and implement a useful JSON v1 without reflection, generic derivation or a representation Moth cannot express correctly |
| 9 | Programme review | this plan | Deferred | Audit useful completeness, choose whether another candidate deserves a package design and leave the tracker coherent |

### Package-specific boundaries

#### `@core/text`

Follow `core-text.md`. The accepted v1 uses Unicode scalar indices consistently across length,
character access, search positions and slicing. Exact search does not normalize or case-fold text.
Runtime JavaScript may use native exact string search, but scalar-position conversion and Unicode
whitespace semantics stay Moth-owned.

Reuse the compiler-owned Rust Text evaluator infrastructure delivered by the prerequisite checkpoint.
Eligible deterministic operations gain Rust const-eval parity as they are added. Fallible `char_at`
and `slice` keep Error semantics even though the initial evaluator cannot fold error channels.

Text indices/counts use I32 under the accepted exact contract. Host string
length limits and offset conversions remain separately checked. The current
profile-based implementation does not claim that cutover has landed.

Collection-valued `split`, `join`, `lines` and character surfaces wait for a final collection-valued
binding route. Unicode case conversion, case folding, normalization and grapheme APIs wait for pinned
Moth-owned Unicode data rather than host Unicode versions.

#### `@core/random`

Keep bounds and result-domain semantics portable. Decide seeded or reproducible generation only in
the package design checkpoint. Backend-local algorithms remain permitted until sequence identity is
explicitly promised. Default numeric APIs use I32/F64. A different exact-width
API needs its own accepted signature and range contract.

#### `@core/math`

Start with an inventory because the package is already broad. Add common omissions, not specialised
numeric subfields. Consume the F64-only exact contract without adding F16/F32
overloads or generic Math. Package-specific `round` and approximation rules
remain in the Math reference rather than inheriting cast or Dec rounding.

#### `@core/time`

Keep monotonic time, elapsed durations and UTC timestamps distinct. JavaScript `Date` behaviour is an
implementation source, not a semantic authority. Civil dates, time zones and locale-sensitive
formatting need their own careful design before implementation.

Opaque Duration/TimeMark/Timestamp representations remain package-owned contracts.
A host f64 used internally is not automatically a source-visible F64 value.
Numeric API parameters/accessors use F64 while opaque range, units and read
boundaries remain unchanged. Wider integer support alone does not accept a
nanosecond representation or silently alter the existing time ABI.

#### `@builder/web/canvas`

Follow the canvas README. A broad package slice is intentional. Exercise mutable opaque handles,
error recovery, runtime asset reachability, image and pixel data, templates and long-running visual
programs. WebGL belongs to `@builder/web/graphics`.

#### HTML and CSS templates

Use this v1 inventory for design review. Implementation stays paused. On
activation, move the decisions into each living package plan and update the
public references, examples and tests with the corresponding code.

Both packages are MothSource. Keep each `@package.moth` easy to scan. Introduce
the package and its sections with `$doc` on the relevant declarations and use
`--` for standalone headings. Re-export constants directly from private helpers
such as `attributes.moth`, `forms.moth` and `tables.moth`. Check the two sets of
facade names together against the [fixed template prelude](../../../docs/moth-templates/template-scope.mtf).
Regular `.moth` callers import the names they use. Follow the
[template layout conventions](../../../moth-formatter.md#template-layout).

In v1 each element declares its own slots and presence guards. Repeat the
common declarations in the same order so readers can compare elements
directly. Callers can reuse inserts such as `checked` and `items.center`.

**HTML building blocks**

Keep common modern body elements and a few shortcuts that remove repetitive
markup. Leave document metadata to the builder, list shorthand to Markdown
and behaviour to separate libraries. Leave rare and obsolete elements, SVG
and MathML outside this package. Authors can write specialised `$html` directly.

```text
main header footer nav section article aside address search div span
h1 h2 h3 h4 h5 h6 p hr br
bold italic underline strikethrough strong em small mark sub sup abbr time
blockquote q cite del ins code pre codeblock kbd
ul ol li dl dt dd
a img picture source figure figcaption audio video track iframe canvas
details summary dialog
form label input checkbox radio select option optgroup textarea button
fieldset legend datalist output progress meter
table caption colgroup col thead tbody tfoot tr th td table_rows headers cells
checked disabled required readonly multiple selected open novalidate
controls muted autoplay media_loop playsinline submit
```

- Keep `bold`, `italic`, `underline` and `strikethrough` for `b`, `i`, `u` and `s`.
  Keep `strong` and `em` distinct. Replace uses of the nonstandard `large`
  element with an appropriate element and `text.larger`.
- On single elements, declare `id` and `class` first, followed by element-specific
  named slots, `style` and finally `attributes`. Use the HTML attribute name
  for each key. Supply scalar values once by convention. Repeated inserts
  concatenate in order without a separator. Put a list of classes in one
  insert such as `[$in class:signup compact]`.
- Use `$supplied` to emit each optional attribute once. Omit an absent `value`
  on `option` so the label supplies the value. `[$in value:]` requests `value=""`.
- Require the strengthened `$escape_html` before relying on it for quoted
  values and plain text. Encode at the receiving element. Treat CSS and raw
  `attributes` fragments as trusted input. Each raw fragment supplies its
  separator. Validate untrusted URLs separately.
- Pass one target in position 1 for `a` and `img`. Keep resource and generated
  route references intact through placement. The link body holds markup.
  The image body supplies plain alt text, as in `[img, @assets/moth.png:Moth logo]`.
  Keep an empty alternative for decorative images. Other void elements have
  no content slot.
- Use `select` directly. The syntax migration releases `checked`. The later
  generics migration releases `type`. Wait for each spelling where required
  and avoid interim aliases. Default `input` to `text` and `button` to `button`.
  Fix the input type on `checkbox` and `radio`. Supply `submit` as a value insert
  (`[$in type:submit]`). Use plain text for option labels and textarea bodies.
- Declare each supported boolean only on relevant elements. For example,
  `checked #= [$in checked:]` activates `[$supplied checked:checked]` on
  checkboxes and radios. Omit the entire insert to turn the marker off.
  Even `[$in checked:false]` supplies the key. Use `media_loop` as the key
  and marker for HTML `loop`. Unknown keys receive ordinary slot diagnostics.
  A generic input cannot enforce every combination of type and attributes.
- Keep `table`, `tr`, `th` and `td` literal. Migrate the existing automatic
  tables in the docs to `table_rows`. It wraps each row in `tr`. Within a row,
  `headers` wraps each child in `th scope="col"` and `cells` wraps each in `td`.
  Apply `header_style` to the first row by position and `row_style` to the
  remaining rows. The choice of `headers` or `cells` determines cell markup.

```moth
[table_rows:
    [headers:[:Name] [:Age]]
    [cells:[:Priya] [:24]]
    [cells:[:Rob] [:28]]
]
```

Give `table_rows` the common slots on the table itself. Limit `headers` and
`cells` to `style` for the repeated cells. A shared `id` would repeat on every
cell. Use literal elements for individual attributes, spans or mixed cells.
A direct child loop forms one group. For one row per iteration, put `tr`
inside the loop in a literal `table`.

Start with these element-specific slots for links, images and common controls.
Omit `action` and `method` to use the browser defaults. A label can wrap a
control or refer to its explicit ID. Generating a page leaves submission
handling to the server.

```text
a                 target rel
img               width height loading
form              action method enctype autocomplete novalidate
label             for
input             type name value placeholder autocomplete required disabled readonly
checkbox radio    name value checked required disabled
button            type name value disabled
select            name required disabled multiple
option            value selected disabled
textarea          name rows cols placeholder required disabled readonly
```

**Inline CSS**

Keep common utilities flat. Group related alternatives in constant anonymous
Custom Types whose fields hold [stored inserts](../../../docs/templates/template-slots.mtf).
Use familiar Tailwind names where they fit. Leave arbitrary values to inline
CSS and larger scales, variants and compatibility to other packages.

```text
block inline inline_block display_none flex inline_flex grid
flex_row flex_col flex_wrap flex_nowrap whitespace_nowrap
w_full h_full box_border relative absolute fixed sticky cursor_pointer
style_text

text.left text.center text.right text.justify text.smaller text.medium
text.larger text.underline text.no_decoration
font.bold font.normal font.italic
items.start items.center items.end
justify.start justify.center justify.end justify.between
overflow.auto overflow.hidden overflow.x_auto overflow.y_auto
object_fit.cover object_fit.contain
```

Each utility contributes one complete declaration ending in a semicolon.
Use weights 700 and 400 for `font.bold` and `font.normal`. Use `flex-start` and
`flex-end` for the alignment utilities and `space-between` for `justify.between`.
The element wraps all contributions in one `style` attribute in source order.
`style_text` collects the declarations alone for reuse. Migrate the six existing
alignment and size constants under `text` without aliases. Preserve the relative
`smaller` and `larger` sizes and the CSS keyword `medium`.

```moth
items #= (
    start = [$in style, $css "inline":align-items:flex-start;],
    center = [$in style, $css "inline":align-items:center;],
    end = [$in style, $css "inline":align-items:flex-end;],
)
style_text #String = [:[$slot style]]
```

Wrap the result of `style_text` in a named insert to reuse a group of
declarations in a template head. This `@entry.moth` example keeps the
destination on `toolbar`.

```moth
@core/html div
@core/css flex, items, style_text

toolbar #= [$in style:
    [style_text, flex, items.center:]
]

[div, toolbar:Tools]
```

Exercise both packages together in a form. Check the same inserts through
explicit imports and the template prelude, including projection from a group,
source order, absent and explicitly empty values and unsupported markers.
Verify one `style` attribute on the form with the display, direction and gap
declarations in that order. The input receives `required` and the button
receives the submit type. Neither contribution belongs to the form.

```moth
[form, flex, flex_col:
    [$in class:signup]
    [$in action:/subscribe]
    [$in method:post]
    [$in style, $css "inline":gap:1rem;]
    [label:
        Email
        [input, required:
            [$in type:email]
            [$in name:email]
        ]
    ]
    [button, submit, font.bold:Subscribe]
]
```

#### `@builder/web/graphics`

Follow the graphics README. The package stays close to WebGL2 and below any scene or engine
abstraction. Each binding prerequisite is a shared binding-boundary capability accepted in its
canonical owner. `graphics.frame` waits for a scheduler-backed host wake-up with bounded registration and teardown.

#### `@core/io`

Follow `core-io.md`. `io` is the broad high-level host-capability facade and the only Core
package with a prelude alias in regular `.moth` files. It may overlap a focused package at the
convenient edge without duplicating that package's API or semantics. Input stays global,
application-oriented and pull-driven through explicitly torn down handles.
Targeted browser event control belongs to `@builder/web/*`. Sleep, timers, event waits
and network completions require the Channels V1 scheduler and trusted host adapters. A synchronous
Moth callback can process an event once Moth receives it.

#### `@core/collections`

Do not redesign sorting. The accepted sorting plan already lives in this directory. Retain its
contract and link it from the collection plan.

Review non-sorting gaps against collection, borrow and memory-management authorities. Operations such
as whole-domain clear may carry lifetime and retained-edge meaning, so package convenience must not
outrun those contracts. Consume fixed integer/Byte map-key eligibility, numeric
ordering and compact scalar strides through their shared owners. Use I32 indices
and lengths without broadening the accepted collection API.

#### `@core/json`

The package is accepted as this programme's one new Core package. Its representation is not accepted
yet.

The package design must decide parsing, serialization, value inspection, object and array access,
construction, number handling, ordering and error semantics. It must not assume reflection, automatic
struct conversion or generic derivation. Defer any operation whose final Moth value shape cannot be
represented. Account explicitly for U64/I64 values, binary floating precision and
exact Dec scales. Do not assume a JavaScript Number conversion preserves every
Moth numeric value or that MON's public representation is automatically the JSON API.

## Candidate capability domains

These lists guide later design review. They are not accepted package names, APIs or roadmap
commitments.

Likely Core candidates:

- structured data formats beyond the accepted JSON work
- portable text and binary encoding after its own API design. Delivered Byte is a primitive prerequisite, not an accepted encoding/bitwise package surface
- URL and URI parsing and construction
- richer text pattern search, with regular expressions considered only after semantics are chosen
- networking and HTTP after async, task and host-capability design
- filesystem and path operations after cross-target capability ownership is clear

Likely Web Builder candidates:

- DOM querying and mutation
- browser storage
- navigation, location and history
- clipboard and file selection
- browser-specific input and event surfaces
- browser animation-frame scheduling beyond the accepted `@builder/web/graphics` `graphics.frame` scope
- fetch after the async and task model exists

Cryptography is deliberately absent. Do not add it as a Core candidate, example or implied future
package.

A candidate becomes a package only after a focused design checkpoint establishes:

- why the capability belongs in first-party Moth
- its origin and builder availability
- its exact scope
- portable or host-specific semantics
- the required Moth value shapes
- its fallibility and capability boundaries
- whether existing packages already own the need

Only then add a package row to the packages and builders progress matrix.

## Roadmap and progress ownership

The main roadmap:

- links this umbrella programme once
- records the programme's current state, including what blocks the next package phase
- does not list each child package plan
- retains the later package dependency and manager foundations work as a separate item

This umbrella:

- owns implementation order
- links living package plans
- records blockers and current package activation state
- keeps candidate capability domains explicitly non-authoritative

The packages and builders progress matrix:

- records implemented package and project-builder status
- records the most useful accepted next extensions while context is fresh
- does not design package APIs
- does not track backend implementation details
- adds a package row only after its scope is deliberately accepted

The compiler progress matrix:

- records language, compiler, memory and backend status
- retains target support even when a package exposes the feature
- does not duplicate package API inventories

Canonical package docs:

- own accepted public types, functions, semantics, fallibility and limitations
- must be updated in the same phase that changes an accepted contract

Living package plans and `@builder/web/*` package READMEs:

- preserve implementation rationale, quirks, prior blockers, rejected approaches and future work
- never override canonical documentation

## Programme phases

### Bootstrap - branch and tracking setup

Delivered before Phase 0:

- split package and project-builder progress into its own matrix
- link package reference pages to that matrix
- create this umbrella plan and living-plan rules
- move the accepted collection sorting plan into the package programme directory
- sync the package branch with the published diagnostics data-layout checkpoint

### Phase 0 - package foundations hardening

Implementation merged, phase not formally closed:

- removed `PackageOrigin::Standard` and Standard-tier documentation
- kept `PackageOrigin::Dependency` for later package-system work
- added `just first-party-deps` to `just validate` with scoped first-party roots
- the guard now reuses the HTML JS module scanner, inspects inventoried Core helper and inline JS,
  and allows only exact `RuntimeModuleRegistry` specifiers
- no cryptography Core package examples were present in canonical docs
- all Core and Builder package names now use the reserved `@core` and `@builder` roots, with Core
  at `@core/<name...>` and Builder at an explicit path below `@builder/`
- every registered Moth-source package publishes through a directly contained `@package.moth`,
  while ordinary project modules keep their optional root combinations and binding-backed packages
  stay facade-free

The guard classifies ECMAScript module loading lexically through the HTML JS scanner: static and
dynamic `import`, `require` and re-export forms. Host-driven script loading of any shape is outside
that classification, including classic-worker `importScripts`, `new Worker(url)`, an injected
`script` element and specifiers reaching `eval` or `new Function` through a string or `fetch`
response.

That boundary is now a decision, not an open question: the ownership statement in
`validation.mtf > First-party dependency audit` names the lexical scope and the excluded host forms,
and the scanner dispatch stays as it is. The guard enforces a promise about declared dependencies,
so arbitrary runtime evaluation is not in its reach at any dispatch size, and teaching the scanner
call-expression semantics would add a false-positive surface without closing the hole. The excluded
forms are defended instead by compiler ownership: first-party JavaScript is either a physical asset
under one of the four audited roots or an inventoried fragment in compiler sources, generated
runtime glue is emitted from those owned sources, and both routes reach the repository through
review. A green guard result therefore proves lexical module-loading cleanliness, and host-driven
loading is a named manual review boundary.

Historical Phase 0 package validation snapshot (checkpoint-specific, not current-state evidence):
Phase 0's mandatory `just validate` gate was open on the warning-denied native Clippy lane. At that
snapshot, `cargo test --workspace --quiet -- --format terse` passed 5,986 tests;
`just test-feature-matrix` passed all 8/8 standard lanes; `just feature-lane-check` reported zero
findings; `just source-audit` audited 1,389 files with zero findings; `just first-party-deps`
visited 21 files and 80 JavaScript sources with zero findings; the documentation and timer-erasure
checks passed; and `bench-ci` passed all 82 benchmark preflight cases.

The integration suite reported 1,937/1,959 correct with 22 failures. Running the same suite on
`main` reported the same 22 failing cases, so the diagnostics refactor introduced no additional
integration failures. The package-owned focused cases were green: `--tag math` was 14/14,
`--tag time` was 29/29 and `--tag core-packages` was 42/42. `bench-scaling` passed its constant
and nominal series but the inherited generic-instantiation series fitted n^1.82 against its n^1.70
budget.

The remaining Clippy findings were warning-denied unused imports, variables and mutability in the
merged compiler/test tree, and the broad formatter check reported inherited unformatted files.
These were upstream shared-tree validation blockers rather than package API or runtime failures.
The package implementation did not alter diagnostic payloads, source/path ownership, HIR call
representation or build-graph construction. This snapshot predates the accepted
Phase 2 continuation synchronisation and later MON integration. It establishes
neither current validation results nor the programme's current parallel schedule.

### Phase 1 - activate the living package workflow

Delivered and merged:

- created and accepted `core-text.md` from the required living-plan structure
- completed the `@core/text` API and implementation audit, recorded as its current surface and
  implementation debt
- settled the useful v1 scope with the user
- updated the tracker row and the packages-and-builders Core text rows
- verified package-plan links and lifecycle wording

No `@core/text` implementation belongs in this phase, and none landed.

### Compiler foundation checkpoint for result-slot-dependent package work

The compiler-owned native result-slot and Core constant-evaluation work is a capability gate, not a
programme-wide pause. It gates the `@core/text` v1 slice and any other package slice that needs
truthful result slots or compile-time Core evaluation. Package work on the existing external ABI,
including hardening and current-surface expansion of an already registered package, is not gated by
this checkpoint. Coordinate shared numeric/ABI changes through the policy above.
The required merged checkpoints must provide:

- typed semantic expression owners and dense HIR with truthful zero/one/multiple success slots and a separate error channel through backend-neutral analysis and supported lowering
- the typed `ExternalConstEvalOp` metadata and one AST-owned dispatch path
- Rust evaluation of the existing five `@core/text` operations
- JS/Rust semantic parity tests and runtime-helper elimination for folded calls
- required versus opportunistic fold refusal, deterministic evaluator limits and ordinary constant materialisation, including optional and multiple-result boundary coverage

Start a result-slot-dependent phase only from `main` containing the native result capability. A
Core-folding-dependent phase additionally requires the Core evaluator checkpoint. Text v1 requires
both. The remaining hardening of the umbrella is not a new package gate once these capabilities
have merged and the package's own prerequisites pass. Adopt their final owners directly and remove
any planning assumptions made obsolete by the implementation. Do not build a package-local evaluator,
rehydrate an old expression tree or add tuple/fallible result wrappers to bridge unfinished work.
The main roadmap controls when the paused package programme resumes. Coordinate edits
with the owners of any result or numeric representation being replaced.

### Phase 2 - `@core/text` current v1 slice

Follow `core-text.md`. Implement only the accepted, representable surface after the compiler
foundation checkpoint above has landed.

Mandatory closeout: full phase gate plus the text rich integration scenario and Rust/JS const-eval
parity evidence for every eligible new deterministic operation.

### Phase 3 - `@core/random` current v1 slice

Create and accept `core-random.md`, then implement its bounded v1 surface.

Mandatory closeout: full phase gate plus statistical tests that remain deterministic and contractual.
Do not use flaky distribution thresholds as the only correctness evidence.

### Phase 4 - `@core/math` current v1 slice

`core-math.md` exists and Math was activated out of order, because hardening its already-registered
surface needed no new compiler capability. Delivered: existing-behaviour coverage for the original
eighteen functions, the registration cleanup, and the accepted scalar expansion of thirteen
functions and three constants over the same external ABI. The numerical contract the expansion
depends on was published in the canonical reference before any of it was implemented, so every new
assertion rests on a published sentence. The three assertions that still fixed an approximating
result to an exact decimal - `cbrt(27)`, `hypot(3, 4)` and the aliased `exp(1.0)` - became bounded
comparisons after an external pause review, so no exception survives.
A Wasm lowering set and const-eval folding remain open, each needing its own accepted decision.

Mandatory closeout: full phase gate plus finite-result, domain edge and integration coverage.

### Phase 5 - `@core/time` current v1 slice

`core-time.md` exists and the v1 slice is delivered. The audit found that the package's observable
behaviour was whatever the host parser and formatter did, so the semantic contract was settled with
the user and published in the canonical reference first. The implementation then matched it: an
explicit grammar and calendar validation with compiler-owned error codes, a fallible `to_iso_string`
over a validating helper, a shared renderable window that makes every rendered string parse back, one
descriptor table for registration, and the accepted Duration and Timestamp arithmetic. Remaining
candidates are a Wasm lowering set and explicit duration range rules.

Mandatory closeout: full phase gate plus deterministic parsing, conversion and monotonic-time
contract coverage. Keep wall-clock tests independent of the machine's current date and time.

### Phase 6 - `@builder/web/canvas` expansion

Refresh the canvas README and accept the slice scope with the user. Runtime canvas wrappers stay in
`@builder/web/canvas`. Activate [HTML and CSS templates](#html-and-css-templates) separately.

Mandatory closeout: full phase gate plus at least one substantial visual-program integration case,
runtime asset reachability checks and failure coverage for unavailable handles or invalid operations.

### Phase 7 - `@core/io` scope and current v1 slice

`core-io.md` exists and the scope and prelude review is accepted. Phase 1 published and hardened the
snapshot input contract. Portable snapshot additions and the ordered event investigation follow as
separate phases.

Queued `io.set_title` is accepted Core IO design whose implementation belongs to the runtime title
plan. Do not treat it as delivered by this phase.

Mandatory closeout for every accepted IO implementation phase: full phase gate plus rich console,
input, lifecycle and recovery coverage appropriate to that phase.

### Phase 8 - `@core/collections` follow-up and sorting handoff

Create `core-collections.md` and audit non-sorting gaps. Follow
`core-collections-sorting.md` only when its mixed-backend prerequisites are ready.

Do not use this phase to bypass those prerequisites or reopen the accepted sorting contract.

Mandatory closeout: full phase gate plus fixed and growable collection scenarios that exercise
mutation, aliasing, fallibility and retained identity.

### Phase 9 - design and implement `@core/json`

Create and accept `core-json.md` before registering a package symbol.

If the correct design is not representable, retain the accepted package as blocked and record the
missing capability. Do not ship a temporary public representation.

Mandatory closeout for implementation: full phase gate plus nested data, Unicode strings, numeric
edges, invalid input, recovery, round-trip and helper-reachability coverage.

### Phase 10 - programme review and next candidate decision

- audit every package against useful v1 completeness
- remove stale tracker detail
- verify living plans preserve only useful implementation memory
- verify package docs and progress rows agree with implementation
- audit the no-third-party-dependencies guard against all first-party implementations
- review candidate domains without automatically accepting another package
- either select one candidate for a new design checkpoint or leave the programme parked with a clear
  next action

Mandatory closeout: programme-wide correctness, style, documentation, integration-suite and merge
audit.

## Stop conditions

Stop the current package phase and request review when:

- the public API would be shaped by a temporary JavaScript or ABI limitation
- implementation needs a third-party dependency
- a Core contract would expose backend-specific behaviour that was not deliberately accepted
- work requires generic binding-backed functions or an independent shared numeric/ABI redesign
- work crosses into unstable diagnostic payload or source-layout representation
- a compatibility wrapper would preserve a shared type already replaced upstream
- source clauses begin acquiring packages
- package aliases, resolver fallback or transitive visibility enter the programme
- a new package origin or importance tier appears
- `@core/io` scope or prelude visibility expands beyond the scope accepted in `core-io.md`
- collection sorting behaviour diverges from its accepted plan
- cryptography appears as a first-party Core proposal or example
- one package phase crosses more than two unlisted subsystem boundaries

## Completion condition

This programme is ready to park when:

- package foundations use only accepted origin and backing concepts
- the first-party dependency guard is enforced by normal validation
- each activated package has a living implementation companion
- existing packages have coherent useful v1 surfaces for the implemented JavaScript target
- `@core/json` is either correctly implemented or explicitly blocked on a named language capability
- package docs and both progress matrices agree with reality
- every completed package has rich integration coverage
- all remaining work is recorded as a concrete package extension or an explicitly unaccepted
  capability candidate
