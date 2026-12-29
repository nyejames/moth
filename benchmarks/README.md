# Moth Benchmarks

## Purpose

The benchmark system provides a rough compiler-development sanity check. It answers whether a change obviously helped, hurt or did nothing measurable.

It doesn't enforce a pass/fail performance threshold and it doesn't replace correctness tests. Public summaries stay terse so the repository can track them without noise.

## Commands

```bash
just bench-ci
just bench-validate
just bench-check
just bench-frontend-check
just bench-data-layout-check
just bench-scaling
just bench
just bench-frontend
just bench-data-layout
```

`just bench-ci` runs the bounded development gate used by `just validate`. It preflights every standard manifest case once, then measures the quick subset with three iterations. The command never writes local history or tracked summaries.

`just bench-validate` preflights every case without measuring it. Use this when you only need to check the benchmark inventory and execution contracts.

CLI benchmarks and profiling launch the executable Cargo reports for that build. This respects `CARGO_TARGET_DIR`, Cargo's `build.target-dir` and `build.target` settings and the target's executable suffix. Select a single runnable target. Keep build output outside the worktree or in a Git-ignored directory so it doesn't trip the unchanged-worktree check.

`just bench-scaling` runs only the cases named by the manifest's scaling series and reports the fitted growth exponent of each. It answers a question the other modes cannot: not "did this change" but "how does this grow". See **Scaling Series** below.

`just bench-check` runs the full end-to-end CLI suite without writing local history or tracked summaries.

`just bench-frontend-check` runs the focused in-process frontend suite without writing local history or tracked summaries. Use it when compiler-stage changes are too small to read through subprocess noise.

`just bench-data-layout-check` runs the diagnostic data-layout suite read-only. It uses the same in-process frontend engine as `bench-frontend-check`, but selects only cases whose expected outcome is a warning or user diagnostic.

`just bench` records an end-to-end CLI run, updates local raw history under `benchmarks/local-data/`, and updates the current monthly summary under `benchmarks/summaries/`.

`just bench-frontend` records the focused frontend suite through the same local history and monthly summary flow, but under a separate suite kind.

`just bench-data-layout` records the diagnostic data-layout suite under its own history section. Benchmark fixtures in this suite are evidence for compiler memory and timing measurements, not correctness coverage.

Every mode preflights its selected cases before measurement. That successful preflight provides the one warmup. Full check and recording modes then run ten measured iterations per case. `bench-ci` preflights every standard manifest case before it selects 8 quick CLI cases and 10 quick frontend cases for three measured iterations.

Non-recording commands never append local JSONL history or change tracked summaries.

Full-suite read-only runs (`just bench-check`, `just bench-frontend-check` and `just bench-data-layout-check`) print one compact JSON object on stdout after measurement and unchanged-worktree verification. Its line begins with `MOTH_BENCH_EVIDENCE `; parse the JSON suffix after that marker.

The object retains suite and per-case means, medians, standard deviations, workload/source/measurement identities, timing observations and counters, plus protocol/schema, revision, environment and thread identity. It is stdout evidence only: it does not create local system identity or write history or summaries. `just bench-ci` keeps its existing terse output and does not emit this evidence line.

Recorded runs (`just bench`, `just bench-frontend` and `just bench-data-layout`) require a clean committed worktree. The command rejects a dirty or uncommitted repository before fingerprint traversal, compiler construction or history access. Read-only commands (`bench-ci`, `bench-validate`, `bench-check`, `bench-frontend-check` and `bench-data-layout-check`) permit a dirty worktree as long as it stays unchanged during the run.

## Manifest And Stable Identity

`benchmarks/manifest.toml` owns the ordered workload and case inventory. Do not copy those counts into this README; they drift as cases are added.

A workload names the source inputs that determine one compilation workload:

```toml
[[workload]]
id = "speed_test"
entry = "benchmarks/speed-test.moth"
fingerprint_mode = "full_tree"
fingerprint_roots = ["benchmarks/speed-test.moth"]
fingerprint_excludes = []
```

`id` gives the workload a stable authored identity. `entry` selects the file or project passed to the runner. `fingerprint_mode` selects how source identity is computed: `full_tree` uses one root equal to the entry, while `partitioned` uses disjoint strict-descendant roots under a directory entry. `fingerprint_roots` list every authored input boundary that affects compilation. `fingerprint_excludes` remove generated output trees inside those roots, such as `_dev` and `_release`.

Directory-entry workloads declare `fingerprint_mode = "full_tree"` with the entry as the sole root, or `fingerprint_mode = "partitioned"` with disjoint roots under the entry. Schema 4 validates that full-tree roots equal the entry, partitioned roots are strict descendants, and no root or exclude overlaps another.

Each case connects a workload to one typed runner:

```toml
[[case]]
id = "speed_test_build"
workload = "speed_test"
group = "core"
quick = true
expectation = "clean"

[case.runner]
kind = "cli"
command = "build"
args = []
```

Frontend cases use the in-process frontend API:

```toml
[[case]]
id = "type_stress_frontend"
workload = "type_stress"
group = "core"
quick = false
expectation = "clean"

[case.runner]
kind = "frontend"
profile = "dev"
```

Case IDs identify measurements and reports. CLI profiling also selects cases by this ID. They don't derive from paths, commands or compiler names, so moving a fixture doesn't rename its history. Workload IDs let CLI and frontend cases share the same source identity.

## Scaling Series

A scaling series measures one compiler cost across fixtures that differ only in a declared input
size, then fits how that cost grows.

```toml
[[scaling]]
id = "nominal_members"
metric = "frontend.ast.environment"
max_exponent = 1.25
points = [
    { case = "nominal_scaling_40_frontend", size = 40 },
    { case = "nominal_scaling_80_frontend", size = 80 },
    { case = "nominal_scaling_160_frontend", size = 160 },
    { case = "nominal_scaling_320_frontend", size = 320 },
]
```

`just bench-scaling` runs every member case, fits the slope of `ln(metric)` against `ln(size)` by
least squares, and fails when the fitted exponent exceeds `max_exponent`.

### Why this lane exists

Every other benchmark mode compares a case against its own recorded history. That detects a
*change*: something got slower than it used to be. It cannot detect a cost that has been
superlinear since the day it was written, because such a cost never changes — it is equally
quadratic in every run, so every comparison reports "no measurable change".

This is not hypothetical. A per-header deep clone of five whole-module side tables made AST
environment construction `O(n^2)` in module size. It survived the full suite, a dedicated stress
fixture, a complete counter inventory and a recorded optimisation baseline, because nothing ever
asked how the cost grew. It was found by hand-regenerating a fixture at four sizes. This lane makes
that question a command.

Counters do not close this gap either. Every frontend counter was exactly linear while wall time
was quadratic: the counters correctly counted a linear number of calls, and the cost was inside
each call.

### Authoring a series

- **Every point must differ only in size.** Generate the fixtures from one pattern. A series whose
  members differ in shape measures the difference in shape and calls it growth. Manifest validation
  enforces that all points share one runner, but it cannot check that the sources are the same
  shape — that is the author's responsibility.
- **At least three points**, strictly increasing in size. Two points give a single ratio that one
  disturbed run can dominate.
- **Span an order of magnitude if you can.** An `8x` size range separates linear from quadratic
  unmistakably; a `2x` range does not.
- **`metric` must be a Basic timing metric.** The benchmark compiler is built with `--features
  timers`, so Detailed metrics such as `frontend.ast.environment.constant_header_resolution` are
  never emitted and the series will report `UNMEASURABLE`.
- **Size the largest point above a millisecond.** Below that the lane refuses to fit rather than
  report an exponent derived from scheduler noise.
- **`max_exponent` is a budget, not an observation.** Set it to the complexity the pass is supposed
  to have. Do not raise it to accommodate a measurement; a series that exceeds its budget is the
  lane working.

### Reading the output

```text
Scaling series 'nominal_members' — metric frontend.ast.environment — budget n^1.25
        size     metric_ms   size step   time step
          40         5.125           -           -
          80        10.037       2.00x       1.96x
         160        19.609       2.00x       1.95x
         320        39.147       2.00x       2.00x
  fitted n^0.98 — within budget
```

The per-step ratios are what make the verdict readable: doubling the declaration count doubles the
time. The fitted exponent is the value the budget is checked against.

A failing series looks like this. It is the real output this same lane produced before the fix, and
it is the clearer teaching example:

```text
        size     metric_ms   size step   time step
          40        23.125           -           -
          80        79.706       2.00x       3.45x
         160       293.048       2.00x       3.68x
         320      1111.980       2.00x       3.79x
  fitted n^1.86 — EXCEEDS BUDGET n^1.25
```

Doubling the declaration count nearly quadrupled the time. Every case here passed every other
benchmark mode, because each was being compared against its own history and none of them changed.

A series reports `UNMEASURABLE` — and fails — when a metric was not emitted at all, or when the
largest point is too small to fit. Both are treated as failures rather than as passes, because a
series that cannot answer the question must not look like one that answered it favourably.

### Bounded generic bundles

`bounded-generic-scaling/` has CLI `check` and in-process frontend cases at 20, 40, 80 and 160
distinct bundles. Each bundle declares one generic nominal, two receiver methods, a two-method
trait, and a bounded dispatcher called from one small driver. Each driver makes one concrete
application; the drivers keep body size fixed as the module grows. The frontend series measures
`frontend.generated.materialise` with an `n^1.55` budget. `generic_instantiation` separately
measures many applications of shared generic templates.

Regenerate the committed sources with
`python3 benchmarks/bounded-generic-scaling/generate.py benchmarks/bounded-generic-scaling --mode distinct`.
Omit `--mode distinct` and output to a directory under `tmp/` to include the matched controls:
`shared` uses the same nominal across the bundles; `unbounded` dispatches on the concrete
nominal family without a trait limit.

### Numeric inference workloads

`numeric-scaling/` separates body-local inference and selected-width operation costs from the
existing concrete workloads. Each numeric pattern has committed sources at sizes 32, 128 and 512,
except the alias receiver chain at 256, 1024 and 4096, where per-query cost stays below constant
overhead at smaller sizes. The runtime grouped-not pattern uses depths 128, 512 and 2048.
Every pattern has CLI `check` cases and dev frontend cases. Regenerate every point with
`python3 benchmarks/numeric-scaling/generate.py`.

The manifest declares ten `numeric_*` scaling series against `frontend.ast.total`, each with
an `n^1.25` budget for linear construction. The size counts copies, uses, grouped operations,
independent regions, aggregate pairs, catches, mutable cycles, operations per typed chain or
private calls in a failure chain.
These budgets state the intended bound, not an observed fit.

The separate `grouped_not_runtime` series measures the Basic `frontend.hir` metric with its own
`n^1.25` budget. Each source wraps one runtime `Bool` parameter in exactly `depth` repetitions of
`not (` and matching closing parentheses, so the frontend cannot fold the chain to a constant.
Only depth varies. The larger depths target the scaling gate's 1.0 ms measurement floor.
These benchmarks provide performance evidence, not correctness coverage.

| Required shape | Case or series | What the source exercises |
|---|---|---|
| Long numeric copy chain with one late receiver | `numeric_copy_chain_{32,128,512}` | A whole-number origin passes through explicit copies to a final `U64` return receiver. |
| One origin with many independent uses | `numeric_origin_fanout_{32,128,512}` | Independent copies and `U64` parameter receivers share one whole-number origin. |
| Deep alias chain with a receiver at every link | `numeric_alias_receiver_chain_{256,1024,4096}` | Each new copy of the previous alias is passed to a `U64` receiver, so origin queries run at every chain depth. |
| Deep grouped literal arithmetic with a late receiver | `numeric_grouped_arithmetic_{32,128,512}` | Nested literal additions receive `U64` through the final return. |
| Deep grouped runtime logical-not chain | `grouped_not_runtime_{128,512,2048}` | Nested `not` operations around one runtime `Bool` parameter reach HIR without constant folding. |
| Many independent numeric regions | `numeric_independent_regions_{32,128,512}` | Separate literal-arithmetic origins meet separate exact receivers in one body. |
| Numeric collections/maps and generic forwarding | `numeric_aggregate_forwarding_{32,128,512}` | Non-empty numeric collections and maps pass through an identity signature before exact aggregate receivers. |
| Many safety catches with unreachable handlers | `numeric_safety_pruning_{32,128,512}` | Foldable arithmetic protects handlers with error bindings, captures and generic calls. |
| Mutable cycles with concrete/pending operands | `numeric_mutable_cycles_{32,128,512}` | Two-way writes use explicit copies, then combine pending origins with a concrete `I64` operand. |
| Mostly concrete existing program | `speed_test_frontend`, `nominal_scaling_{40,80,160,320}_frontend` | The broad language baseline and explicit-width nominal scaling retain existing source cohorts. |
| Concrete narrow arithmetic and F16 chains | `numeric_narrow_chains_{32,128,512}` | Separate `I8`, `U8` and `F16` parameter-driven addition chains keep each operation at its selected width. |
| Long private failure chain beside a retained generic | `numeric_generic_failure_chain_{32,128,512}` | A generic identity enables AST failure-summary validation; a chain of private calls ends in checked `I32` addition, beside an unrelated body of the same size, under one safety catch. |

New workload IDs above take `_check` or `_frontend` case suffixes. The existing constant chain
resolves compile-time declarations at their own boundaries, so it doesn't represent a pending
origin with a late receiver. Existing folding, generic and collection workloads remain useful
baselines, but don't replace these focused shapes.

Keep selected-width narrow arithmetic and `F16` costs separate from equivalent wide-domain
comparisons. Don't interpret added checks or per-operation rounding as inference overhead.
The [numeric references](../docs/docs/numbers/numeric-literals.mtf) own the language
contracts. Preserve original and migrated cohort identities when comparing historical results,
including any width or cast adaptations. A source change doesn't establish a speedup.

## Source and Measurement Identity

The source workload fingerprint covers the source fingerprint format version, manifest schema version, workload ID, entry logical path, entry kind, fingerprint mode, normalised root and exclude sets, and every included file path and byte. It does not hash runner declarations, `group` or `quick`. Changing source bytes invalidates every case attached to that workload.

The case measurement fingerprint covers the measurement fingerprint format version, benchmark protocol version, timing schema version, the source workload fingerprint, workload ID, this case's runner kind, command or frontend profile, authored runner arguments and expectation. It does not hash sibling cases. Changing one case's runner changes only that case's measurement fingerprint.

Comparison output distinguishes four states for each matching case ID:

- **workload changed**: source fingerprint differs — no speed delta is reported.
- **timing schema changed**: source matches but the timing schema differs — no speed delta or stage movement is reported. The report uses this state even when the numeric timing values happen to be equal.
- **measurement changed**: source and timing schema match but measurement fingerprint differs — no speed delta is reported.
- **timing comparable**: both match — speed deltas and stage movement are computed.

Schema 4 accepts `expectation = "clean"`, `"warned"` or `"diagnosed"`. A clean case must compile without errors or warnings. A warned case must compile successfully and emit at least one warning. A diagnosed case must produce one or more user-facing diagnostic errors; infrastructure failures still fail the run. The `data_layout` group is reserved for in-process frontend cases with the latter two expectations.

## Execution Contract

All benchmark modes use the same case executor. The executor validates the runner and observations during preflight and during every measured iteration. One failure aborts the suite before any history write.

CLI cases run the prebuilt timer-enabled compiler. Benchmark subprocesses receive:

```text
MOTH_TIMERS=bench
MOTH_COUNTERS=off
MOTH_BENCH_STATUS=1
```

A completed `check` or `build` emits exactly one machine status record:

```text
MOTH_BENCH status errors=<usize> warnings=<usize>
```

The executor requires exactly one timing schema record and the matching `command.check.total` or `command.build.total` aggregate:

```text
MOTH_BENCH timing-schema 2
MOTH_BENCH timing command.check.total=<ms>ms
```

The compiler emits one final aggregate line for each non-empty metric, in the
canonical order owned by the timing registry. Duplicate schema or status
records, duplicate live timing metrics, unsupported schema versions, malformed
timing records and non-finite values are invalid. The required command total
must exist. Measured iterations must expose the same timing metric set and
schema; missing or additional timing names across iterations fail the run. A
zero process status can't compensate for reported diagnostics, and a clean
status can't compensate for a non-zero process status.

Frontend cases call the production in-process API. The same executor checks typed error and warning facts, a positive finite total duration, the current timing schema version and a non-empty stable stage set.

## Output Isolation And Artifact Cleanup

File-entry CLI cases run from isolated temporary directories under `target/benchmark-work/` so compiler output never writes into the tracked checkout. Directory-entry cases run from the repository root because their output folders are project-owned and excluded from workload fingerprints.

Directory build workloads declare their generated output roots explicitly in the manifest, for example `generated_output_roots = ["_dev", "_release"]`. Roots are relative to the workload entry, must be strict descendants of it, must be absent when the run starts and must be covered by an explicit fingerprint exclude. They are cleanup authority only; xtask never parses `@config.moth` to rediscover output settings.

Explicit finalisation removes only run-owned roots after measurement. Cleanup completes before repository verification and before any history or summary write. A root that already exists, a tracked root, a symlink replacement or a removal failure aborts persistence. `Drop` is best-effort emergency cleanup only and never defines success.

Repository state is captured before each run and verified after measurement. If the repository changed during a run through source edits, commit changes or unexpected file creation, history persistence is blocked. This prevents recording a baseline from a contaminated worktree.

Recorded CLI and frontend runs require an exactly clean committed worktree at start. Read-only modes permit dirty but unchanged worktrees: they compare and present without appending history. Dirty profile runs still write profile artifacts, but they never append comparable profile history.

## Timing And Counter Controls

Normal benchmark commands build the compiler with the concise `timers` feature.
End-to-end CLI benchmarks run subprocesses with `MOTH_TIMERS=bench` and
`MOTH_COUNTERS=off` so stdout contains one timing-schema header and the final
stable aggregate observations without per-event prose or counter floods.
Focused frontend benchmarks run in-process and read the same timing collector
directly.

Feature roles:

- `timers`: enables command, build-system, Stage 0, frontend, backend, and output
  timing collection. Timers-only builds default to a concise human summary.
- `detailed_timers`: implies `timers` and adds detailed AST substage timing evidence
  plus detailed AST substage timings. It does not enable counters by itself.
- `benchmark_counters`: enables high-volume local diagnostic counters. In a
  counter-only build, counter logging can emit direct `MOTH_BENCH counter`
  lines without timer collection; when combined with `timers`, counters also
  enter the shared timing session. Normal benchmark runs leave counter stdout
  off.

Environment controls:

```text
MOTH_TIMERS=summary   # concise human summary
MOTH_TIMERS=bench     # schema header plus final aggregate MOTH_BENCH lines
MOTH_TIMERS=verbose   # detailed substage evidence plus final aggregate timing lines
MOTH_TIMERS=off       # disable ordinary command timing and timing output

MOTH_COUNTERS=off     # default
MOTH_COUNTERS=summary # stable counter lines plus grouped summary
```

Counter lines are emitted when the compiler has `benchmark_counters` and
`MOTH_COUNTERS=summary`. With `timers`, those lines are
backed by the shared timing session; without `timers`, they are direct output
from counter logging call sites and no timer aggregate is collected. In-process
frontend collection uses an explicit caller-owned session configuration rather
than `MOTH_TIMERS=off`. Do not turn counters on for normal before/after
benchmark runs unless the active investigation specifically needs counter
evidence.

### Published-expression census

The `benchmark_counters` investigation adds `ast_census_*` snapshots at each
completed AST finalizer, including generated sidecars. Across raw probe rows,
sum additive counts and take the maximum of `*_max` gauges; preserve duplicate
metric rows rather than overwriting them. List lengths and capacities count
elements, not bytes. Existing `ast_tir_overlay_lookups` excludes observer reads.
The `frontend_census_*` owning-pass counters are command-global traffic, not
the same denominator as published AST occurrences.

The census covers retained emitted AST occurrences and diagnostic-owned
signature defaults, not unique allocations or every transient/preparation owner.
Inline layouts and the memory probe's whole-compiler allocation deltas do not
measure exact retained AST bytes. Counter-enabled observations include observer
overhead; keep normal timing comparisons counter-off. The activation evidence
and its limits are recorded in `frontend-optimization-results.md`.

### Timer report model

The human `MOTH_TIMERS=summary` report is a short developer scan, not a fourth
benchmark system. It shows one command, one set of compilation boundaries, the
curated frontend and backend sections, and one slowest module. Detailed timers
keep detailed substage evidence; bench mode emits one `MOTH_BENCH timing-schema 2`
header followed by the non-empty final aggregate `MOTH_BENCH timing` lines.
Both benchmark output and the concise report consume the typed schema rather
than inferring architecture from metric strings.

`just bench-report` and the tracked monthly summaries print the timing schema
identity alongside their latest-run evidence. Current records show
`Timing schema: 2`; an obsolete but uniform record remains readable and is
labelled non-comparable, with no speed, stage or counter movement. A record
whose cases carry mixed schemas is explicitly omitted from aggregate report
sections rather than being collapsed into one version. Monthly-summary
rewrites preserve legacy entries without promoting them to a current-schema
claim.

Rows distinguish wall spans from accumulated work:

- command and pipeline rows are wall-clock spans
- boundary rows sum disjoint inventory and compile passes and are labelled
  accumulated work
- frontend rows sum repeated per-module observations and are labelled
  accumulated
- nested AST children are evidence inside the AST parent and are never added
  to top-level accounting

Compilation boundaries name source-backed packages (`@<prefix>`) and the main
project in deterministic registration order. The slowest-module row uses
registered logical module metadata, never absolute filesystem paths, and
defines module work as source preparation plus `frontend.module.semantic_total`.
Optional child rows appear only when the unrounded duration is at least 1ms and
5% of the parent. `Other` appears only when it is at least 1ms or 2% of the
command total.

The zero-cost rule is a hard contract: a compiler built without `timers`
performs no timer-system clock reads, allocations, formatting, environment
lookups, collector operations or context propagation. The erasure gate
(`just timers-erasure-check`) builds a no-timer release binary, scans the
schema-owned metric inventory plus timer-only environment and report markers,
and audits both source roots for direct timer implementation leakage.

The current timing schema is the compatibility boundary. The typed registry owns stable
names, semantic boundaries, wall/accumulated/nested meaning and command
accounting. A change to those meanings requires a schema bump and makes the
old and new observations non-comparable. Data recorded before v1 is legacy;
there is no numeric migration or compatibility alias for provisional names.
Human grouping may combine schema metrics for presentation without changing
their identities. The benchmark protocol and measurement fingerprints carry
the schema version so this reset cannot be hidden as a speed movement.

### Frontend parallelism matrix

For frontend scheduling and parallelism work, run the focused frontend suite with the default
thread count and the fixed Rayon thread counts used by the roadmap plan. Repository Cargo
configuration leaves `RAYON_NUM_THREADS` unset, so ordinary benchmark commands use Rayon's
host-selected default. Set the variable only for an intentional fixed-thread experiment:

```bash
just bench-frontend-check
RAYON_NUM_THREADS=1 just bench-frontend-check
RAYON_NUM_THREADS=2 just bench-frontend-check
RAYON_NUM_THREADS=4 just bench-frontend-check
just bench-frontend-check
```

The `parallelism` frontend group contains tiny serial-threshold cases, many-file preparation
cases, markdown-heavy source-loading coverage, and multi-module directory projects. Use these with
stage timings and optional counters to tune scheduling policy without changing the suite's normal
warmup/measured iteration model.

The current frontend parallelism cases are:

- `tiny-one-file`, `tiny-two-files`, `tiny-seven-files`, and `tiny-eight-files` for serial,
  byte-threshold, and parallel strategy boundaries.
- `many-tiny-files` and `many-medium-files` for per-file versus chunked file preparation.
- `many-markdown-assets` for Stage 0 missing-source loading.
- `many-modules-one-file-each` and `few-modules-many-files-each` for module inventory and
  per-module frontend scheduling.

Use `just bench-frontend-check` for before/after validation because it does not write local
history or tracked summaries. The unset Rayon environment is the `default` thread identity. A
positive `RAYON_NUM_THREADS` value creates a distinct fixed thread identity and invalid, empty or
zero values are rejected. Reports compare only runs with the exact same identity and label that
identity explicitly.

Use `just bench-frontend` only when you intentionally want a recorded run. Default-thread runs
append raw local data under `benchmarks/local-data/` and may update the concise tracked monthly
summary. Recorded fixed-thread runs stay in local JSONL and never update tracked summaries. Raw
local data, expanded counter tables and profile artefacts stay untracked.

### Profiling commands

```bash
just profile                  # default terse filter across all cases
just profile <filter>         # named filter: terse, normal, deep, raw-index
just profile-case <case-id> [filter]     # profile one manifest case ID
just profile-symbolicated [filter]       # request Samply presymbolication
just profile-case-symbolicated <case-id> [filter] # request presymbolication for one case
just profile-build            # build the profiling binary without running Samply
```

Run `just bench-report` first to identify which case and stage are worth profiling.

### Profile drift compatibility

Profile history uses its own protocol version (`PROFILE_PROTOCOL_VERSION`, currently 2) and format version (currently 4). Drift comparison selects a previous run only when system UUID, filter mode, sample rate, and profile protocol version all match. Case-level comparison uses source and measurement fingerprints — not command text — as the comparison authority.

When a case's source fingerprint changed since the previous run, drift reports "workload changed" and the case does not contribute to function, stage, or counter drift. When the timing schema changed, drift reports "timing schema changed" and applies the same exclusion, even if the old and new numeric observations are otherwise equal. When the remaining measurement fingerprint changed (e.g., runner or protocol changed), drift reports "measurement changed" with the same exclusion. Only cases with identical identity contribute to drift aggregates.

Legacy profile history (formats v1 through v3) remains readable but is never selected as a directly comparable previous run because it lacks current protocol version and identity.

Current profile history requires a mandatory measurement identity and a captured revision. Dirty profile runs write artifacts but skip history append, so they never become future drift baselines.

## Measurement Model

CLI wall-clock time is the public rough regression signal. It measures the built `moth` binary as a subprocess, so it includes command startup, project loading, frontend compilation, backend work where relevant, and output handling.

Compiler stage timings are attribution and debugging evidence. They help explain whether obvious movement likely came from command/bootstrap setup, Stage 0 project structure, path resolution, reachable-file discovery, file preparation, dependency sorting, AST, HIR, borrow validation, backend lowering, output writing, or another instrumented stage.

Stage observations are emitted after the completed timing session as one
`MOTH_BENCH timing-schema 2` header followed by stable
`MOTH_BENCH timing <metric>=<ms>ms` aggregate lines when the compiler is built
with `timers` and run with `MOTH_TIMERS=bench` or `MOTH_TIMERS=verbose`. Lines
follow the timing registry's canonical order and are emitted only for metrics
with samples. Human timer prose is developer output only; benchmark parsing
requires the schema header and the aggregate metric set.

Stage 0/bootstrap/path-resolution timings are first-class attribution metrics. A CLI benchmark whose wall time is much larger than the sum of relevant top-level command phases should be treated as an instrumentation gap, not as harmless subprocess noise.

Counter observations are local diagnostic evidence, not public benchmark
results. Stable counter metric names use snake_case or dotted subsystem names
and are emitted as `MOTH_BENCH counter <metric>=<value>` lines only when
counter output is explicitly requested. Counters are stored in local JSONL and
used by local report tooling. Raw counter tables must not be added to tracked
summaries.

The current `frontend.prepare` metric is the schema-owned combined parallel
file-preparation aggregate: per-file tokenization, header parsing, local
string-table work, and deterministic merge/remap into the module table.
Directory projects also record the same metric for incremental Stage 0
discovery: each per-file header preparation and the final retained
header-syntax aggregation are attributed to the owning module and boundary.
Older local records may still contain legacy `file_prepare_ms`,
`tokenize_ms`, or `headers_ms` observations; those schema-less values remain
non-comparable and do not contribute to current reports.

In-process frontend timings call production compiler paths directly and stop at the documented frontend/backend boundary after HIR and borrow validation. They are useful for compiler refactors, but they are still rough development signals rather than precise measurements.

`no measurable change` means no overlapping benchmark case exceeded the deliberately rough comparison threshold.

## Suite Kinds

`end_to_end_cli` is the normal CLI benchmark suite. Its primary metric is subprocess wall-clock time.

`frontend_phases` is the focused in-process frontend suite. Its primary metric is total frontend time, with stage timings used for attribution.

Local history records the suite kind and primary metric so CLI and frontend runs are never compared against each other.

## Case Groups

The typed manifest assigns every case a public summary group. Groups organise reports without changing compiler or runner behaviour.

Groups are public summary labels, not compiler architecture boundaries. The group set is closed and typed in xtask: manifest validation rejects an unknown group value, so a typo cannot silently create a new summary bucket.

- `core`: baseline check/build cases.
- `docs`: documentation project checking.
- `stress`: targeted template, type, fold, pattern, collection, and environment stress fixtures, plus the constant-count and nominal-member scaling series.
- `module`: module/import/dependency graph and import fanout coverage.
- `parallelism`: frontend scheduling threshold, source-loading, and module/file fanout coverage.
- `borrow`: valid borrow and exclusivity coverage.

## Protocol And Format Versions

- Benchmark manifest schema: 4
- Source workload fingerprint version: 3
- Timing observation schema version: 1
- Benchmark protocol version: 4
- Normal JSONL history format: 8
- Profile protocol version: 2
- Profile history format: 4
- Profile run-manifest format: 5
- Profile detailed-observations format: 3
- Profile summary/hotspots format: 4

## Summary Interpretation

Monthly summaries show absolute average times for `all` cases and for each group. Group averages provide context without adding long per-case tables.

`Case spread latest` is spread across different benchmark cases. It is not timing uncertainty.

`**-18ms avg** with 5 faster and 0 slower` means an obvious improvement across shared cases.

`no measurable change` means no overlapping benchmark case exceeded the rough per-case threshold.

`mixed` means at least one case improved and at least one case regressed. Inspect local JSONL or rerun before drawing broad conclusions.

`case set changed` means cases were added or removed, so only shared cases are directly comparable.

`workload changed` means a stable case ID still exists but its workload fingerprint differs. The report excludes that case from speed claims and compares any unchanged cases separately.

## Optimization Phase Protocol

For compiler optimisation phases, run both focused frontend and end-to-end suites five independent
times and compare the benchmark-system medians. Public summaries still print mean (`avg`) movement.
Keep the suite's normal warmup/measured iteration model. Repeat the whole recorded command rather than changing per-case iteration counts.

Use `just bench-report` and targeted `just profile-case <case-id>` runs for attribution. Record
only concise conclusions in `benchmarks/frontend-optimization-results.md` and the tracked monthly
summary. Raw benchmark history, raw profiles, and expanded counter tables stay local-only.

## Stage Movement Interpretation

`Stage movement: ast +22ms` suggests the change likely affected AST construction, but the benchmark is still rough. Confirm with frontend benchmarks or targeted profiling if the change matters.

Only the top meaningful stage movers are shown. Full per-case stage data stays local-only.

Stage movement should explain a benchmark result, not replace it. Treat it as a clue for where to investigate.

## Raw Local History

Detailed run data is local-only in `benchmarks/local-data/runs.jsonl`. Do not commit raw local history.

Raw records include per-case means, medians, standard deviations, timing schema
version, stage timings, counters, suite kind, primary metric name, exact thread
identity, system identity and commit metadata when available. Counters include
work-volume counters and implementation-pressure counters.

The tracked Markdown summaries under `benchmarks/summaries/` are the public record. They must stay concise.

## Local Drilldown Reports

`just bench-report` reads local JSONL only. It does not update tracked summaries or append local history.

Use it for compact per-case, stage, counter, ratio, and unattributed wall-time
detail during active optimisation work. The unattributed wall-time section
compares CLI wall time with the sum of the schema-owned, non-nested pipeline
rows: `build.bootstrap.total`, `build.frontend.total`,
`build.backend.total` and `build.output.total` where the selected command
applies them. It flags cases whose visible pipeline evidence no longer
explains the command cost; the `command.check.total` or `command.build.total`
row remains the headline command total, not an additional pipeline component.

## Local Profiling

Use `just bench-report` to choose a case and stage before profiling. Then run
`just profile` or `just profile-case <case-id>` to collect Samply-backed stack
samples alongside detailed timing observations.

### Two-run model

Each profiling case runs twice:

1. **Observation pass** runs without profiling and collects detailed stage timings.
2. **Samply pass** records stack samples into a raw profile.

The observation pass provides reliable stage attribution without profiler
overhead. Counter fields may still appear in older local records or explicit
counter-enabled investigations, but the normal profiling path is timing-first.
The Samply pass provides call-stack evidence.

### Profiling binary

`just profile-build` builds the profiling binary (`target/profiling/moth` by
default on Unix). It uses release settings with full debug info and
`detailed_timers` for verbose timing evidence. `detailed_timers` no longer
enables high-volume counters by itself. Profile runs prepare symbol directories
for the profiling binary where available. On macOS the xtask path also tries to
create a `.dSYM` bundle beside the executable with `dsymutil` and reports whether its
UUID matches the binary when `dwarfdump` is available. Do not commit the binary
or `.dSYM` bundle.

A profiling run whose hot functions came back as raw addresses fails the command. Artifacts are still written, because they are what a symbolication problem is diagnosed from, but the run reports no attribution and must not be read as if it had. On macOS, use `sample <pid>` with the profiling binary shown in the smoke diagnostic and a workload that runs long enough to attach to.

`--presymbolicate` remains an explicit profiling option. Use `just profile-symbolicated` or `just profile-case-symbolicated <case-id>` when a normal profile reports raw-address function names. xtask maps that request to the Samply flag supported by the installed CLI (`--presymbolicate` or `--unstable-presymbolicate`) and warns when neither flag is available.

### Filter modes

Filter modes control how much detail appears in summaries:

| Mode | Purpose | Keeps |
|---|---|---|
| `terse` | agent-first default | top 8 Moth-owned functions per case, top 3 cases in root summary |
| `normal` | human + agent investigation | top 20 functions per case, top 8 cases in root summary |
| `deep` | pre-refactor investigation | top 50 functions per case, all profiled cases, caller/callee context |
| `raw-index` | artefact generation only | raw profile and observation logs, no parsed hotspots |

`terse` is the default when no filter is specified.

### Output layout

```text
benchmarks/local-data/
├── profile-runs.jsonl              # derived local history (not raw profiles)
└── profiles/
    └── <run-id>/
        ├── agent-summary.md        # start here
        ├── profile-drift.md        # drift report when comparable history exists
        ├── profile-hotspots.json   # aggregated hotspot metadata
        └── cases/
            └── <case-id>/
                ├── summary.md
                ├── detailed-observations.json
                ├── profile-shape.txt      # written when symbolication fails
                └── profile.json.gz
```

Profile summaries include symbolication health. If most hot function names are raw `0x...` addresses, the summary marks symbolication as failed and function hotspots should not be treated as actionable. A failed-symbolication case also writes `profile-shape.txt`, which records the profile table shape, first function names, libraries, and native-symbol metadata for parser/debug-info investigation. Stage timings, plus any present counters, from the observation pass are still useful in that state.

Recorded command lines are POSIX shell text. Each line names the profiling binary, recreates and enters the run directory with `mkdir -p <dir> && cd <dir> &&`, sets the benchmark environment `MOTH_TIMERS=bench MOTH_COUNTERS=off MOTH_BENCH_STATUS=1`, and runs the command. A replay still works after the profiling run removed that directory. Shell-safe arguments stay bare, every other argument is single-quoted, and a line is labelled non-runnable when an argument has no UTF-8 spelling.

`profile-hotspots.json`, the root `agent-summary.md`, and each per-case
`summary.md` identify the current timing schema alongside their schema-owned stage
observations. Profile report generation rejects obsolete or mixed-schema case
data; profile history remains the authority for cross-run comparability and
drift exclusion.

### Drift thresholds

When comparable profiling history exists, drift reports flag significant changes:

- **Function drift**: at least 300 samples, at least 1.0% inclusive share, at least 2.0 percentage-point delta, and at least 20ms estimated delta.
- **Stage drift**: at least 5% change and at least 10ms absolute delta.
- **Counter drift**: at least 3% change with a meaningful absolute delta.

Drift is attribution evidence. It does not prove an optimisation or regression.

### Rules

- Do not commit raw profiles, `profile-runs.jsonl`, or anything under `benchmarks/local-data/`.
- Profile evidence is attribution, not proof. Use benchmarks to validate or reject changes.
- Public summary rules under `benchmarks/summaries/` are unchanged by profiling.

## Adding Cases

Add cases through `benchmarks/manifest.toml`:

1. Choose an existing workload when the new runner measures the same source inputs. Add a workload only when the entry or authored input boundary differs.
2. Give the workload and case descriptive lowercase IDs with underscores. Treat both IDs as persistent history keys.
3. List every source or config input under `fingerprint_roots`. Exclude only generated paths inside those roots. Never exclude authored assets.
4. Choose the typed CLI `check` or `build` runner, or the frontend `dev` profile. Keep runner arguments explicit and ordered.
5. Set the expectation that matches the workload: `clean` for a successful warning-free compile, `warned` for a successful compile with warnings, or `diagnosed` for expected user-facing diagnostic errors. Add the case to the quick subset only when it gives useful bounded coverage for normal development validation.
6. Run `just bench-validate`, then `just bench-ci`. Run the matching full non-recording suite when the case affects performance work.

New normal-suite fixtures must compile successfully and exercise a distinct compiler or build-system path. Prefer one representative fixture over near-duplicates. If a fixture exposes a compiler bug, fix the compiler and add canonical coverage under `tests/cases/`. Data-layout fixtures are the exception: they are evidence for diagnostic memory/timing measurements, never correctness coverage, and must not move or duplicate `tests/cases/` assertions. Don't weaken, annotate or reshape any benchmark source to hide an infrastructure failure.

Keep the public group list short. Reuse an existing group unless a new group makes summaries clearer.

Adversarial fixtures under `benchmarks/adversarial/` are compiler churn discovery workloads, not
public language examples. They should remain valid successful programs or projects, but they may
combine many surfaces in ways that are intentionally dense so profiling can expose frontend
allocation, lookup, folding, import, and lowering pressure.

## Fixture List

- `speed-test.moth`: broad baseline language and compiler exercise covering constant folding, templates, structs, receivers, collections, and control flow.
- `benchmark-root-single-file.moth`: root-level single-file check case that
  exercises the non-project single-file path.
- `template-stress.moth`: deeply nested template composition, slot usage, before/after wrappers, and formatter directive stress.
- `code-highlighter-stress.moth`: one large `$code "moth"` constant whose source-like body
  exercises the compile-time HTML code formatter over a realistic mix of tokens.
- `type-stress.moth`: type and method-heavy source with structs, choices, aliases, receivers, and constructor patterns.
- `fold-stress.moth`: constant folding coverage with large arithmetic trees, chained dependencies, and const record creation.
- `default-parameters-32.moth`: 32 functions with arithmetic `I32` and `String` signature
  defaults, each called with both arguments omitted, so every call site fills two defaults.
- `pattern-stress.moth`: pattern and match coverage including exhaustive choice arms, guards, payload capture, and relational patterns.
- `collection-stress.moth`: collection operations and loop coverage with mutations, range loops, nested iteration, and fallible fallback patterns.
- `environment-stress.moth`: AST environment building, type alias expansion, nominal structs and choices, receiver catalog construction, generic declarations and instantiations, and body validation/type resolution.
- `nominal-scaling/nominal-scaling-{40,80,160,320}.moth`: the `nominal_members` scaling series.
  One generated pattern at four sizes, with a fixed count of four constants at every size, so
  member-shell and capacity-fixup cost scales independently of constant resolution. Regenerate the
  whole series from one pattern; never hand edit a single point.
  Numeric fields and results use explicit I32 and F64 types throughout the pattern; changing
  numeric domains must preserve every size, declaration and driver workload.
- `constant-scaling/constant-chain-{32,128,512}.moth`: the `constant_chain` scaling series, a
  dependency chain of compile-time constants at three lengths.
- `generic-scaling/generic-scaling-{20,40,80,160}.moth`: the `generic_instantiation` scaling
  series. Each driver passes a distinct concrete type through five generic function calls and
  two generic constructors with explicit receiving types. Adding drivers grows the instance
  count without growing individual function bodies.
- `numeric-scaling/` and `parallelism/`: see Numeric inference workloads and Frontend parallelism
  matrix above.
- `data-layout/diagnosed/` and `data-layout/warning-heavy.moth`: the diagnostic data-layout suite
  (`just bench-data-layout`), an expected-error project and a warning-heavy file measured for
  diagnostic memory and timing, never correctness.
- `docs`: the repository documentation project (`docs/@config.moth`, `docs/`), measured as a
  real multi-page site through `check` and the frontend profile.
- `module-graph/`: small multi-file project with cross-file imports, constants and templates.
- `import-fanout/`: multi-file project with repeated imports, aliases, wrapper declarations and cross-file constants for string-table interning and module-graph resolution.
- `module-root-stress/`: directory project with config parsing, multiple
  reachable module directories, and irrelevant non-Moth trees for Stage 0
  module-root/path-resolution attribution.
- `module-root-role-mix/`: directory project combining many skipped source directories,
  output-producing and API-only module roots and a source-backed package whose cosmetic root name is
  not `@mod.moth`.
- `external-js-imports/`: HTML project with annotated JavaScript imports, runtime helper imports, opaque external types, namespace imports, and external free functions.
- `borrow-stress.moth`: valid mutable/exclusive access and borrow-validation coverage.
- `adversarial/one-module-kitchen-sink.moth`: dense single-module churn across imports, constants,
  aliases, nominal types, choices, traits, generics, templates, collections, maps, receivers, and
  external package calls.
- `adversarial/deep-scope-churn.moth`: nested functions, control blocks, loop scopes, and local
  declaration pressure for scope-frame creation and ancestor lookup.
- `adversarial/template-render-plan-churn.moth`: nested template composition, slots, inserts,
  before/after wrappers, repeated slot replay, and runtime template rebuilding.
- `adversarial/constant-dag-churn.moth`: large compile-time constant dependency DAGs, arithmetic
  folding, const records, and folded templates.
- `adversarial/expression-rpn-churn.moth`: expression parsing and RPN lowering pressure through
  choice matching, mutable stacks, checked operators, and value recovery.
- `adversarial/generic-trait-churn.moth`: generic structs and functions, structural trait
  matching, calls through bounds and concrete instantiations.
- `adversarial/collection-map-borrow-churn.moth`: valid collection/map mutation, fallible
  operations, mutable receiver calls, and borrow-checker side-table pressure.
- `adversarial/import-external-churn/`: HTML project fixture with import fanout, cross-file
  constants/types/helpers, core package calls, and repeated external JavaScript free-function
  usage.

## What Not To Do

- Do not treat small timing changes as precise performance measurements.
- Do not add per-case tables to tracked summaries.
- Do not add raw counter dumps to tracked summaries.
- Do not add expensive counters that require new full-pipeline traversals without a targeted investigation.
- Do not treat counter movement as an optimisation result unless timing moved meaningfully too.
- Do not compare CLI and frontend suite results manually as if they were the same metric.
- Do not commit `benchmarks/local-data/`, generated benchmark outputs, or old benchmark result folders.
- Do not add failing diagnostic cases to benchmark suites.
- Do not weaken a valid benchmark fixture to avoid fixing a compiler regression.
- Do not derive new case IDs from paths or commands.
- Do not compare changed workload fingerprints as speed movement.
- Do not add many fixtures that stress the same path in slightly different ways.
- Do not raise a scaling series' `max_exponent` to make it pass. The budget states the complexity the pass should have.
- Do not hand edit one point of a scaling series. Regenerate every point from the same pattern, or the fit measures the edit.
- Do not read a profiling run whose symbolication failed. That command now fails; raw addresses are not attribution.
