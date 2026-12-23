# Lappet runtime and embedding design

> Accepted runtime direction. The `runtime` feature delivers engine, instance,
> limit, fault, staging, resource and context mechanics through roadmap
> milestones 2 and 3. [The roadmap](../roadmap.md) owns implementation status
> and the remaining design checkpoints. An open checkpoint is not permission to
> invent its contract during implementation.

Lappet is Moth's official native WebAssembly execution library, Rust host bridge
and future package infrastructure. It belongs to the Moth workspace. Every
user-facing command stays under `moth`. There is no `lappet` executable.

Evaluate each runtime decision against two environments: an embedded Rust game
engine and a native server. Browser applications use browser builders rather
than executing inside Lappet.

## Authority and ownership

| Owner | Contract |
|---|---|
| [Compiler](../../../docs/compiler-design-overview.md) | Language semantics, canonical identities, compilation and validated backend handoffs |
| [Build system](../../../docs/build-system-design.md) | Project graphs, builder selection, assemblies, lifecycle inputs and output ownership |
| [Builder SDK](../../../docs/developer-docs/project-builders/overview.mtf) | Rust-facing builder definitions and host-binding descriptors |
| [Memory lowering](../../../docs/developer-docs/memory-management/runtime-and-backend-lowering/runtime-and-backend-lowering.mtf) | Value access, lifetime topology, physical ABI and validated memory plans |
| [Wasm optimisation](../../../docs/developer-docs/wasm-optimisation/overview.mtf) | Optimisation goals, pass ownership and compiler/runtime measurement policy |
| [Package manager](package-manager.md) | Acquisition, managed-package eligibility and admission policy |

Moth compiles and validates. Lappet executes the resulting Wasm with the
specified imports and runtime contract. The builder owns application behaviour,
host packages, scheduling and lifecycle policy. Lappet supplies mechanisms for
those policies rather than another compiler, game loop or server framework.

Use compiler-produced types, call identities, result contracts and layout facts.
Do not reconstruct them from raw Wasm signatures, source spelling or package
names. Runtime validation of an artefact's imports and bytes is still required.
It checks the execution boundary rather than repeating semantic compilation.

## Users and workspace dependencies

A power user embeds the compiler and Lappet as Rust libraries, provides host
packages and controls the rest of the native application. A user choosing an
official bundled builder needs only the distributed Moth CLI and its supported
host platform. The CLI distribution supplies the required builder code and
libraries without asking that user to install Rust, Cargo, Node.js or another
runtime. Repository development tools have separate prerequisites.

A custom builder may use the compiler without Lappet. A small device can execute
Moth output with its own interpreter and selected runtime services. This does
not require the Moth compiler to run on the device or become `no_std`.

The repository-root `moth` Cargo package owns the compiler library.
`crates/moth-cli` owns the CLI package and its `moth` executable:

```text
moth-lexical  <- moth-mon
moth-host     (no workspace dependencies)
moth          -> moth-lexical, moth-mon, moth-host
lappet        -> wasmtime           with the `runtime` feature
              -> moth-host          with the host adapters
              -> moth               with the future `packages` feature
moth-cli      -> moth, lappet
```

`moth-host` is the accepted home for the data the compiler and Lappet must
agree on: the host descriptor vocabulary first, then the host value types, the
host manifest's value types and the ABI's reserved names and frame-layout rule
as each gains a real consumer. It holds no Wasmtime type and no
compiler-internal type. The compiler keeps everything semantic, including the
registry conversion and manifest production, and re-exports the crate as
`moth::host`. Lappet's runtime never depends on the compiler. Only its future
package feature does, and that feature never pulls in Wasmtime. `moth-host` is
extracted at `crates/moth-host`. Lappet does not depend on it yet because the
runtime has no consumer for its descriptors. That edge arrives with the host
adapters.

The workspace defaults to `moth-cli` for root Cargo commands. Its features
forward to the compiler's matching features. Explicit compiler and workspace
validation retains library coverage independently of those defaults.

The CLI owns argument parsing, terminal presentation and scaffolding. Compiler
and build services retain compilation, output planning and writing, diagnostic
contexts and compiler instrumentation. High-level service handoffs keep raw
frontend stages and output internals private. Developer execution services such
as Boracle and the integration runner retain their compiler-owned implementation.
Builder selection passes a concrete builder value into one constructor. Its
stored backend and internal trait module remain private.

Keep Wasmtime out of the compiler library's dependencies. Preserve established
public facades without forwarding libraries, and keep executable discovery,
installation and release packaging attached to the CLI package.

The package-management library must be usable without Wasmtime. Prefer narrow
feature isolation in this crate. Extract another crate only when a real
compilation or ownership boundary needs it. Using Lappet as a library does not
make a custom builder an official Moth environment.

## Runtime strategy

V1 uses Wasmtime with Cranelift as its only native compiler. The confirmed
engine policy below comes from milestone 2's evidence over authored core Wasm
fixtures. The engine sets every option it relies on explicitly in
`crates/lappet/src/runtime/engine.rs`, so a Wasmtime upgrade can't change the
profile through a changed default.

| Policy | Confirmed value |
|---|---|
| Wasmtime | `=50.0.1` with `default-features = false` and the `std`, `runtime` and `cranelift` features |
| Compiler strategy | `Strategy::Cranelift`, set explicitly. `Strategy::Auto` isn't a policy |
| Native optimisation | `OptLevel::None` for development, `OptLevel::Speed` for release |
| Register allocator | Backtracking. Wasmtime 50.0.1 marks the faster single-pass allocator not production-ready |
| Inlining | Disabled |
| Parallel compilation | Not compiled in |
| Wasm proposals | Multi-value on. Memory64, custom page sizes and relaxed SIMD off. Threads and GC aren't compiled in. The other toggles follow the pinned Cranelift profile until compiled Moth output shows what it needs |
| Wasm stack | 512 KiB per guest entry |
| Epoch interruption | Enabled on every engine. Each guest entry takes an optional deadline in ticks. With no deadline Lappet sets the furthest deadline explicitly. The embedder advances the epoch and Lappet starts no timer thread. One deadline covers every scope helper and the export in a scoped call |
| Fuel | Disabled |
| Wasm backtraces | Capture on, bounded to the release default of 20 frames. The `backtrace` Cargo feature stays off |
| Native host calls | No Lappet timeout. The builder owns host IO policy |

The native optimisation level is independent of Moth's compilation profile. Use
supported configuration APIs, not a custom native backend or patched engine. V1
does not expose a Winch strategy selector or arbitrary Cranelift tuning.
Reopening `SpeedAndSize` or parallel compilation needs recorded evidence and a
policy change.

Lappet performs no Wasm post-processing optimisation. The shared optimisation
authority owns work done before Wasm emission and work delegated to native
code generation. Native optimisation settings cannot change source types,
safety validation, error contracts or memory-model legality.

V1 defers persistent compiled-code caches, AOT cache reuse and compiler-free
deployments. Reusing an already compiled module inside a running application is
allowed. Benchmarks distinguish that reuse from cold engine compilation and
record exactly which state is reused.

Publish support only for tested host and Wasm-feature combinations. The first
platform review evaluates Linux x86-64 and AArch64, macOS x86-64 and AArch64 and
Windows x86-64. These are validation candidates, not an implementation claim.
Validate Cranelift's Wasm feature support and host CPU on each advertised
platform. Reject unsupported requirements rather than selecting another
compiler. Winch can be reconsidered after upstream stability, compatibility
and measured performance justify it. Other engines and targets are later work.

## Rust bindings

Rust is the sole native host-binding interface in V1. The current `moth::host`
surface uses manual descriptors. The accepted `#[moth::host_function]` and
`#[moth::host_type]` conveniences will feed the same checked registration path
when delivered, but they aren't available APIs today. Lappet has no executable
host adapters yet. It does not introduce another signature
language, global plugin scan or general reflection system.


A builder describes its API once for compilation and installs the corresponding
Rust implementation for execution. Resolve and check imports before application
entry. Rust invokes only explicitly selected Moth callable exports through
checked wrappers. A public Moth package declaration is not automatically a host
export, network endpoint or a revived `moth_start` convention.

The Rust caller receives a manifest-validated handle for each selected export,
with typed arguments and results. Several ordered success slots may use a Rust
tuple at this API boundary without introducing a Moth tuple or another signature
model. A builtin Moth `Error!` is a distinct declared-error result, while guest
traps, boundary faults and host failures remain runtime failures. Callers do not
select arbitrary Wasm functions, pass raw Wasm carriers or reconstruct types from
their physical signatures. The adapter consumes the compiler's host manifest.

A compiled artefact intended for host-selected calls has no implicit Wasm start
entry. Its selected functions run only when the builder calls them. The compiler
must emit no Wasm start section for that artefact and Lappet must reject one
before instantiation. Generic core Wasm fixtures may still exercise Wasm start
semantics independently of this compiler-produced artefact contract.

The V1 profile contains exact scalars except `F16`, strings, one optional layer,
the builtin `Error!` channel, explicit host context and opaque Rust-owned
resource parameters. Exports may also return ordered multiple results. The
[native host ABI](../../../docs/developer-docs/memory-management/native-host-abi/native-host-abi.mtf)
fixes their physical encoding and lists the V1 support table. Byte buffers,
records, choices, collections, multiple results on host imports and resource
results are deferred beyond V1. Each needs its own approved shape, conversion,
layout and cleanup before any binding accepts it. This extends the existing
restricted host profile deliberately rather than claiming that every Rust type
already has a Moth representation.

Keep these invariants throughout that work:

- Semantic types and result slots remain distinct from Wasm carriers and Rust
  layouts. `u8` is not automatically Moth `Byte`, and `repr(C)` does not make a
  Rust struct a Moth ABI type.
- Inputs have the documented non-retaining access contract. A call-scoped Rust
  view is allowed only while its backing storage remains valid. The adapter may
  copy. It promises values and lifetimes, not universal zero-copy access.
- The host retains no ordinary Moth reference after the call. Ordinary mutable
  Moth storage is not exposed through arbitrary Rust references or implicit
  copy-in/copy-out writeback.
- Returned ordinary values become independent Moth storage through the approved
  allocation and result ABI. Opaque resources remain host-owned identities.
- Validate ranges, Unicode, lengths, handles and result shapes before exposing
  a successful value. Binary-float import results cross raw and the compiler's
  external float guard decides their delivery. Preserve declared errors
  separately from traps and boundary faults.

The native host ABI defines allocation and cleanup control flow as well as
signatures, through staged text and call scopes.
[Host ABI adapter responsibilities](host-abi.md) owns Lappet's side of it.
Runtime-internal marshalling helpers must not accidentally create an
unrestricted callback or guest re-entry facility.

## Trusted host libraries and Core implementations

A builder or an explicitly selected Lappet implementation can depend on Rust
libraries and vendor C libraries through Rust FFI. The Rust wrapper owns the C
ABI, allocator pairing and native safety obligations. Lappet sees only the
registered Rust-to-Moth contract.

These libraries run as trusted native host code, outside the Wasm sandbox.
Guest instruction limits do not make blocking native code interruptible or
prevent native memory corruption. The embedding author chooses which libraries
to expose. The Moth package manager does not fetch, compile or dynamically load
native host extensions as a consequence of adding a Moth dependency.

Runtime privilege is distinct from Moth's constraint evidence. Arbitrary Rust
bindings registered by an embedder remain untrusted for `must NOT_USE_FAST_MATH` and
`must NOT_FAIL`, even though they execute with native host privileges. Only
officially approved vendored Rust implementations can carry compiler-authorised
per-callable evidence, and that evidence may declare fast semantics, traps or
recoverable failure. Neither Lappet usage nor a user-declared Rust adapter
grants constraint trust. This does not change managed package eligibility.

Lappet provides reusable native Core implementations. Canonical Core signatures,
access/effect facts and semantics remain compiler-owned. Reuse direct Wasm
lowering or compiler runtime helpers where they already implement an operation.
A scalar helper should not acquire a Rust host transition merely because this
crate exists. Compiler memory helpers are not ordinary foreign host bindings.

The compiler chooses the implementation route for each reachable Core operation:
direct lowering, a compiler runtime helper or an explicitly provided native Core
implementation. This selection uses canonical Core identities and validated
target capabilities. It must not infer native imports from source spelling or
silently recategorise a Core binding as a builder-authored host package.

The Core catalogue exposes a real V1 boundary mismatch. `@core/time` returns
opaque `Duration`, `TimeMark` and `Timestamp` values, and `@core/io` returns
opaque `Input` from `input.new()`. The general native host-binding profile permits
opaque resource parameters but not results. A compiler-owned Core provider and
representation decision must cover those functions before claiming native Core
conformance. This does not grant resource results to arbitrary Rust host bindings
or permit a second Lappet-side type registry.

Trusted scalar-parametric Core registrations and file-backed JS/WAT authoring
remain under their Moth owners. Concrete types are resolved before target and
adapter selection. The generics work creates neither a generic foreign
container ABI nor permission to guess Dec or error-channel representations.
Lappet consumes delivered contracts without duplicating the provider or generic
specialisation machinery.

## Official Core and custom environments

Official executable builders provide the complete documented Core catalogue
through official native or browser implementations. Host-dependent operations
retain their canonical capability gates or declared unsupported outcomes.
An unavailable window title cannot become a successful silent no-op.

The first conformance checkpoint records each Core operation's semantic owner,
implementation route, target capability requirement and executable test case.
Cover both directly lowered and native-backed operations. A registered name or
an available Rust function does not establish that its semantics are supported.

Documented approximation, nondeterminism and host differences belong in the
individual Core contracts and conformance tests. Builders cannot privately
weaken exact numeric, error, ownership or access semantics. The LSP and check
are tooling overlays over a selected builder's surface, not separate runtimes.

Custom builders may provide any subset of Core for local application code,
including none. Reserved Core identities and preluded `io` remain reserved.
Recognition does not imply that an executable implementation is available.
Compiler-internal helpers needed by advertised language features remain required,
even in an environment without public Core APIs.

Official package-manager admission is stricter than local compilation. Custom
builders can acquire only no-core managed packages, even if they use Lappet and
implement every Core API. Official Core eligibility comes from Moth-maintained
builder certification, never a self-declared flag or matching signatures. The
package-manager design owns this policy and its future trust checkpoint.
Certification is a trusted choice made by the official build/CLI distribution
from its maintained first-party builder catalogue. It is separate from the
builder's public identity, package declarations and output-manifest owner. A
custom builder cannot promote itself by choosing a reserved name or installing
Lappet. Each certified environment must have conformance evidence and a declared
capability/support matrix before it is eligible for managed Core dependencies.

The HTML builder remains the initial browser implementation owner. Keep Core
semantics outside it and separate reusable browser implementations from HTML
routing and document assembly. Extract browser support into another crate when
another real builder needs it, not as speculative V1 structure.

## Instances, resources and scheduling

An execution instance owns its store, Moth memory and lifetime-scoped host state.
An embedder chooses a sendable instance, which may move between threads and
holds only `Send` host values, or a thread-bound instance, which stays on one
thread and holds any host value. The
[host resource and context API](host-resources.md) owns both kinds.
Compiled code may be shared without sharing mutable instance state. Resources
have a registered type, runtime owner and lifecycle. Reject stale, wrong-type,
foreign-instance and conflicting-access handles before constructing Rust
references. Two different handles do not prove two distinct mutable resources.
Observable close and teardown follow explicit contracts, not incidental Rust
or guest finalisation timing.

V1 calls are synchronous. The builder supplies lifecycle roots to compiler
validation and chooses when Moth runs. A game can keep one gameplay instance per
world. A server can use application or request isolation without implicit global
state sharing. A lifecycle root does not automatically require one new Wasm
instance, but reuse must preserve isolation and cleanup.

Arbitrary guest callbacks and re-entry into the same active instance are outside
V1. A trap, boundary fault or host fault quarantines its instance, which is
then dropped and never called again. The V1 helper set has no reset helper, so
reuse after a fault needs a later ABI version.
[Host ABI adapter responsibilities](host-abi.md#faults) owns the fault table.
Neither retries nor transactional rollback of earlier host IO are implied by a
Moth error.

The accepted Moth language [Channels V1 contract](../../../docs/docs/async/channels.mtf)
requires a portable suspension/host wakeup and cancellation handoff before the
full Wasm backend. The existing Lappet synchronous V1 runtime profile adds no
event loop, task scheduler or background callback delivery. The later async
checkpoint must validate small native mechanism fixtures and extend the closed
host ABI before native Channels execution, without general guest re-entry or
retaining arbitrary Moth references. The builder owns lifecycle and execution
policy; Lappet supplies the approved runtime mechanisms.

## Capabilities and failures

Install only the imports the builder explicitly provides. No ambient filesystem,
network or WASI capability is granted by default. The limits and fault
disposition below are confirmed V1 policy. A caller passes `InstanceLimits` when
it instantiates, and the defaults below apply unless it sets another value. The
runtime installs the instance's limits before any guest code runs, including
the start function.

| Limit | Confirmed value |
|---|---|
| Linear memory per instance | 256 MiB default, configurable through `InstanceLimits::max_memory_bytes` |
| Instances, memories and tables per store | One of each, fixed |
| Table elements per instance | 65,536 default, configurable through `InstanceLimits::max_table_elements` |
| `memory.grow` past the ceiling | Returns `-1` without a trap. The real-application gate confirms this against Moth's memory contract |
| Fault disposition | Any trap, limit or deadline exhaustion or host fault quarantines the instance, which is then dropped |

A module whose declared memory or table exceeds the instance's configured limit
is rejected before instantiation. Denied guest growth reaches the guest as `-1`
and isn't a fault. Lappet never retries a faulted instance and never rolls back
host IO already performed.

Preserve normal Moth errors, guest traps, adapter violations, operational host
failures and compiler diagnostics as distinct outcomes. A failed native contract
cannot manufacture an undeclared Moth error channel. A package's install-time
security assessment does not remove the need for runtime isolation.

HTTP, cryptography and other rich server helpers are later design. They may
remain builder-owned or become reusable Rust companion libraries. V1 establishes
the host mechanism without making these APIs mandatory Lappet packages.

## Foreign code and later extensions

V1 executes Moth core Wasm and registered Rust host imports. It does not load WIT
components, generate Canonical ABI adapters or execute C libraries compiled to
foreign Wasm. The earlier value-only WIT profile remains a possible first future
component contract, not a permanent ban on richer interoperability.

Native Wasm and the browser JavaScript/Wasm family are Moth's official execution
targets. A future full-stack builder composes them rather than adding another
language backend. Other native-code targets are outside the supported roadmap.

JS and WAT file-backed bindings require an explicit builder and target provider.
Lappet has no JavaScript execution. The scalar WAT provider work does not imply
that arbitrary external WAT/Wasm packages are available in Lappet. Its trusted
Core helpers and test fixtures are separate from managed foreign-package support.

## Validation and design gates

Begin runtime experiments with small core Wasm fixtures and public Wasmtime APIs.
They can establish a host adapter or runtime mechanism while Moth's Wasm backend
is incomplete. They do not prove the eventual Moth ABI or complete Core support.
End-to-end delivery waits for validated compiler export/import, layout and memory
handoffs, then uses real Moth projects in both priority environments.

The roadmap requires separate approval of workspace integration, host ABI,
platform features, official Core conformance and package-manager contracts. The
runtime policy and the boundary limits are confirmed and live in this page and
[host ABI adapter responsibilities](host-abi.md). Freeze each remaining gate at
its owning checkpoint. Keep current status and validation evidence in the
roadmap instead of treating design prose as a passing implementation test.
