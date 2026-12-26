# Contributing to Moth

Moth is an early-stage project. Right now, things are moving very fast. While core design is shifting less and less, there is still a lot of foundational work to do.

This project is **closed to contributions** until its reached more of a hardening, optimisation and "extra feature proposals" phase.

Get in touch if you're interested in discussing the project. Please don't yeet PRs at the repo, they won't be accepted.

This codebase uses AI in a measured capacity. See the [AI policy](./HUMANS.md) for more info about what this project considers acceptable AI generated code.

---

## Language and current support

- [User-facing documentation](docs/docs/)
- [Progress matrix](docs/docs/progress/@entry.moth)
- [Roadmap](docs/roadmap/roadmap.md)

## Compiler and memory design

More technical details about the language, compiler and build system.

- [Compiler design overview](docs/compiler-design-overview.md)
- [Build system overview](docs/build-system-design.md)
- [Memory-management overview](docs/developer-docs/memory-management/overview.mtf)
- [Design scope](docs/docs/design-scope/)
- [Repository index](index.md)

## Development standards

- [Code style](docs/developer-docs/style-guide/style-guide.mtf)
- [Testing standards](docs/developer-docs/style-guide/testing.mtf)
- [Validation gates](docs/developer-docs/style-guide/validation.mtf)
- [Benchmark and profiling workflow](benchmarks/README.md)

See the hosted docs site for the compiled versions of these mtf files.

The root `moth` package is the compiler library. `crates/moth-cli` owns the
`moth` executable and is the default Cargo package, so `cargo run -- ...`
continues to launch it from the repository root. Install the CLI from source
with `cargo install --path crates/moth-cli --locked`. Use explicit package
selectors for compiler tests and checks.

## Versioning and releases

Moth uses [Obvious Versioning (ObVer)](https://nyejames.com/pages/obver) for
public releases of the compiler, official tooling and Moth-native packages.
Bundled packages share the compiler's release identity. Rust crates retain
independent SemVer versions.

The linked specification is the authority. Moth adopts compatible updates to
ObVer and reviews any breaking change to the standard separately. Update the
[official Rust parser](https://github.com/nyejames/obver_parser) revision in
`xtask/Cargo.toml` and regenerate `Cargo.lock` when adopting compatible updates.
Validation uses the pinned parser and never fetches the specification.

The root `VERSION` file holds one canonical ObVer identifier. The compiler
embeds it for `moth --version`, help and compiler bug reports. Source builds
report the pinned release target, not proof that they were publicly released.

During prerelease development, Moth uses year-only versions with labels
`alpha`, `beta`, `rc` or `pre_release`. Start at minor zero and increment it
for each tagged release in that year. Reset it to zero when moving to a later
year. Labelled prereleases carry no stable compatibility guarantee.
Unlabelled releases are blocked until Moth adopts a stable release policy.
These are Moth's release conventions, not restrictions on ObVer generally or
on ordinary user project metadata.

Commit the updated `VERSION` and run `just release-check` to check the
candidate against the release tags on origin without modifying them. Run
`just release` from the clean worktree to validate and tag that exact
revision, then push the tag to start release CI. The command takes no version
argument. CI checks the tag against the pinned version before building packages.
Published tags and release assets must remain immutable. Release tags reserve
identifiers even if publication fails. Prepare one release at a time.

## Testing

The complete testing policy is in [testing.mtf](docs/developer-docs/style-guide/testing.mtf).

Use focused tests while working on a feature branch, for example:

```sh
cargo test -p xtask cache::tests
cargo test -p moth-lexical
cargo test -p moth-mon
cargo test -p moth --lib mon_syntax_parity
cargo test -p moth-cli
cargo run --quiet -- tests --case <id>
```

The independent codec suite lives in `crates/moth-mon/tests/`. Shared lexical
and numeric tests live with `moth-lexical`. The real-source cross-parser suite
at `src/compiler_tests/mon_syntax_parity/` compares expected exact-width typed
values under equivalent receiving contexts. Cover map entries, empty maps
and contextual `::Variant` values there. Check the writer's exact output
as well as decoded values. Use `gaps.rs` for intentional differences and
remaining gaps such as source Unicode escapes. These checks cover the
standalone codec and source parsing independently of Moth-native `$mon`,
automatic schema extraction or static builder support.

Run `cargo test -p moth-mon --doc` and `cargo test -p moth-lexical --doc` when
changing the crate examples.

Intermediate branch commits use the smallest checks that cover their changes.
Run `just validate` at important boundaries. Reserve `just validate-full` for
final plan or feature merge preparation and release readiness. Every commit
landing on `main`, including documentation-only commits, needs full validation
of its resulting tree. The expensive package-scoped feature matrix runs on
tagged releases, or explicitly with `just test-feature-matrix` when a feature
change needs isolated-configuration coverage. The validation guide owns the
exact evidence rules.

## Command guide

- `cargo check -p <package>` - quick compile check during branch work
- `cargo test -p <package> <filter>` - focused Rust tests for a slice
- `cargo run --quiet -- build docs --release` - documentation-only branch checkpoint
- `cargo run --quiet -- tests` - complete integration suite
- `cargo run --quiet -- tests --case <id> [--backend <id>]` - exact focused integration run
- `cargo run --quiet -- tests --tag <tag> [--tag <tag>]` - logical AND tag selection
- `cargo run --quiet -- tests --list [filters]` - list selected suite metadata without compiling
- `cargo run --quiet -- tests --audit` - validate and write the complete suite inventory
- `cargo clippy` - lint the default CLI package and its dependencies
- `just clippy` - lint `moth`, `moth-builder-fixture`, `moth-cli`, `moth-host`, `moth-lexical` and `moth-mon` with default features and targets
- `cargo fmt` - format with Cargo's default package selection
- `just fmt` / `just fmt-check` - format or check the same six packages
- `just validate` - routine correctness at important feature-branch boundaries
- `just validate-perf` - non-recording benchmark and scaling evidence when the change needs it
- `just validate-full` - full merge-readiness validation with performance and timer-erasure checks, without the executing feature matrix
- `just test-feature-matrix` - complete package-scoped feature matrix, blocking on tagged releases or available explicitly
- `just release-check` - check the pinned ObVer candidate and origin tag history
- `just release` - validate, tag and push the pinned prerelease version from clean HEAD
- `just cache-maintain` - conservative timing-report retention and a soft target size warning
- `just cache-evict-preview` - preview explicit workspace dev/test eviction before `just cache-evict`
- `just bench-check` - non-recording performance evidence
- `just bench` - intentional benchmark-history recording (updates the benchmark log)
- `just bench-report` - inspect local benchmark history
- `just profile-case <case> [filter]` - profile a selected benchmark case

Source audit and honesty audit include `src`, `crates/moth-cli/src`,
`crates/moth-cli/tests`, `crates/moth-host/src`, `crates/moth-lexical/src`,
`crates/moth-mon/src`, `crates/moth-mon/tests` and `xtask/src`.
Feature-lane coverage also inspects the builder fixture and Lappet sources.
Routine formatting and Clippy cover the six packages listed above.
The first-party dependency gate checks Cargo metadata, including development
and build edges: `moth-lexical` depends on no workspace package and `moth-mon`
may depend only on `moth-lexical`, never `moth` or `xtask`.

[validation.mtf](docs/developer-docs/style-guide/validation.mtf) owns exact gate scope,
shared Cargo defaults, cache safety and feature coverage. `rust-toolchain.toml` pins the exact
Rust release and `.node-version` pins the Node release used for validation; CI consumes both.
Environment overrides remain available.
