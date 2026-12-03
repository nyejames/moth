# Bug reports

A lightweight queue for unresolved bugs and issues discovered during other work or a Correctness audit. Any agent may record an unrelated, non-blocking concern here and return to its task without starting a formal audit. This includes concrete documentation, test, redundancy and efficiency leads found outside the current scope.

Check for an existing entry before adding one. Name where the problem lives, what was observed or looks suspicious and a useful next investigation. Distinguish confirmed defects from unverified hypotheses. Keep the format flexible and the entry short when evidence is limited. Follow [the audit guide](./roadmap/audit-guide.md) for formal audit coverage and findings. Remove an entry in the commit that resolves it.

## Open

### Function-local constant inserts are rejected before composition

- Found: runtime template helper escape fix review, 2026-11. Confirmed by a source probe. Reported as pre-existing.
- Where: final-value validation of function-body constant bindings.
- Observed: inside an ordinary function, `insert #= [$in title:Priya]` is rejected with `MOTH-SYNTAX-0022` at `$in`, even when the only use composes it into `[card:[insert]]` and `card` defines `[$slot title]`. The equivalent stored insert at module scope is accepted for composition.
- Investigate: first distinguish [direct composition from runtime arguments](#stored-insert-reads-are-gated-by-context-kind-rather-than-position). Simply removing the declaration before HIR lets `return [: [show(insert)]]` reach HIR and fail with `MOTH-INFRA-0001` instead of a source diagnostic. Removing the declaration before static selection also loses the span of a helper-only inactive branch and leaks its `$fast_math` evidence into `$safe_math` validation. Preserve authored validation, then omit the helper from runtime lowering while leaving it available to composition.

### Stored inserts read through namespaces or constant records do not compose

- Found: runtime template helper escape fix verification and final integration audit, 2026-11. Confirmed by source probes. The integration audit reproduced the namespace forms on base `84cc4c945` and checkpoint `df60b63ac`.
- Where: template heads route a bare identifier helper, including a directly imported one, through `declaration_reference_expression` and `rebuild_const_template_reference`. A qualified namespace leaf such as `h.insert` stays a plain reference, and `resolve_field_member` in `src/compiler_frontend/ast/field_access/field_member.rs` returns a const-record field read without rebuilding the helper as a template.
- Observed: `[card: [h.insert] body]` in a runtime function or a module binding fails with `MOTH-INFRA-0001` at HIR lowering. In a `~[...]` fragment it failed with `MOTH-INFRA-0001` on base and now reports a misleading `MOTH-SYNTAX-0022` "cannot escape as a standalone runtime value", because statement-root templates keep the enclosing `Module` context kind. With `pattern #= (slot_value = [$in style: red])`, the constant `stored #= [card: [pattern.slot_value] body]` is rejected with `MOTH-SYNTAX-0022` as not fully foldable, and `[card: [pattern.slot_value] [n]]` in a runtime function fails with `MOTH-INFRA-0001`. `template-slots.mtf` says imported wrappers and constant-record projections preserve slot routing. Runtime value reads of these spellings outside templates are rejected with `MOTH-SYNTAX-0022`.
- Investigate: rebuild a stored helper read through a namespace leaf or record projection as a template in composition positions, as identifier heads already do, then add success coverage for constant, runtime-template and `~[...]` composition.

### Stored insert reads are gated by context kind rather than position

- Found: runtime template helper escape fix final review verification, 2026-11. Confirmed by source probes on base `84cc4c945` and the candidate.
- Where: `ContextKind::admits_structural_helpers` in `src/compiler_frontend/ast/module_ast/scope_context.rs`, used by `reject_runtime_slot_insert_helper` in `src/compiler_frontend/ast/field_access/parse_chain.rs`. Template heads and call arguments inside them inherit the template parsing context, while `parse_statement_template` in `src/compiler_frontend/ast/statements/body_dispatch.rs` keeps the enclosing kind.
- Observed: with `local #= [$in style: [: red]]` and `show |text String| -> String`, the expression template `x = [: [show(local)]]` fails with `MOTH-INFRA-0001` "non-renderable template constant", because the call argument is admitted as if it were a composition position. The statement root `~[: [show(local)]]` correctly rejects the read with `MOTH-SYNTAX-0022` (`MOTH-RULE-0052` on base). Parsing statement roots in the template context would fix the `~[...]` namespace diagnostic above but turn this correct rejection into `MOTH-INFRA-0001` and change catch eligibility in `~[...]` heads.
- Investigate: admit stored helpers only in direct template head or body value positions, through a composition flag that call-argument and operand parsing do not inherit, then parse statement roots in the template context with a rejection fixture for catch in `~[...]` heads.

### Constant collections of stored inserts reach HIR

- Found: runtime template helper escape fix final integration audit, 2026-11. Confirmed by a source probe on the candidate and reported identical on checkpoint `df60b63ac`.
- Where: runtime reads of constant collection elements, outside the stored-helper checks in `src/compiler_frontend/ast/field_access/`.
- Observed: `items #= {[$in style: red], [$in style: blue]}` with `loop items |item|: ~out = item` in a runtime function fails with `MOTH-INFRA-0001` "Template constant reached HIR constant expression lowering before AST materialized it".
- Investigate: classify a collection whose elements are stored `$in` helpers when it is read as a runtime value and report `MOTH-SYNTAX-0022` at the read.

### Borrow diagnostic names an internal HIR temporary

- Found: runtime template helper escape fix final integration audit, 2026-11. Confirmed by a source probe.
- Where: borrow diagnostics that render a compiler-introduced HIR temporary as a user name.
- Observed: `items #= {[:red], [:blue]}` with `out ~= ""` and `loop items |item|: ~out = item` in a function reports `MOTH-BORROW-0003` "Cannot mutably access `out` while shared alias `__hir_tmp_0` is still needed later".
- Investigate: whether the loop over a constant collection should borrow at all here, and render compiler temporaries by their authored source expression rather than their internal name.

### Dev server snapshot containment checks and reads symlink targets by name

- Found: dev-server symlink containment fix review, 2026-11. Confirmed by code trace; requires a concurrent writer inside the output root, so stable trees are contained.
- Where: `capture_served_artifacts` in `src/projects/dev_server/build_loop.rs` canonicalises a symlink target, checks it is inside the output root, then reopens the target by path.
- Observed: if capture pauses after verifying a contained alias, the alias is retargeted to another contained file and its former target is replaced by an out-of-root symlink, the reopen publishes the external bytes under the alias's HTTP key. The directory branch also checks and reopens by name. An unowned hard link to an external file is served in both the old and new code; path containment cannot distinguish it.
- Investigate: anchor traversal at the verified output-root handle and open entries beneath it (openat with no-follow semantics, or a capability-style filesystem crate), then read the same handles. This needs platform-specific APIs or a new dependency, so decide the approach before implementing. Decide separately whether hard links to external files are inside the boundary.

### Nested match ending without `else` fails to parse in a non-final arm

- Found: const evaluator Phase 3 audit, 2026-11. Reproduced with the baseline binary.
- Where: match arm body parsing in `src/compiler_frontend/ast/statements/branching.rs`.
- Observed: an arm `0 =>` whose body is an option match ending in `|x| => return x`, followed by `else => return 3`, reports MOTH-SYNTAX-0028. The same nested match parses when it ends with `else =>` or sits in the last arm.
- Investigate: `parse_match_block` assumes that an arm header after `;` belongs to the match it just closed. Dropping that check for all nested matches fixes the valid outer-arm case but loses the dedicated diagnostic for a stray `;` between `none =>` and `|x| =>` in an inner option match. Decide how to detect a misplaced delimiter without treating indentation as syntax or trial-parsing the next arm against multiple subjects.

### Repeated work in single-file namespace validation

- Found: Core/Builder package namespace and config filename final review, 2026-11.
- Where: `ModuleNamespaceSet::for_single_file` in `src/build_system/create_project_modules/module_namespace/mod.rs` and `single_file_namespace_inventory` / `eligible_child_directories` in `src/build_system/create_project_modules/source_tree_index.rs`.
- Observed: a selected `@entry.moth` or `@mod.moth` builds a `ProjectModuleGraph` and project namespaces only to validate reserved-root claims, then discards them. The registered-prefix collision probe for an ordinary selected file can list the same parent directories again for each registered source package prefix. No user-visible cost has been measured.
- Investigate only if measurements show a material cost. Bounded single-file mode uses the graph and namespaces to validate reserved-root claims, then discards them. Later synthetic traversal resolves dependencies from inventory keys and filesystem facts, so there are no later project namespaces to reuse. For ordinary files, the prefix probe already shares the root listing. Measure repeated listings below that root before grouping prefixes by shared parents.

### Deferred catch eligibility skipped in inactive static-`if` branches

- Found: failure-fact retention review follow-up, 2026-11. Confirmed defect; pre-dates this branch. Needs a design decision; see Investigate.
- Where: `StaticIfCandidate::publish` in `src/compiler_frontend/ast/module_ast/finalization/static_if_specialization.rs` rewrites the AST before `AstBuiltinFailureSummaries::compute` in `src/compiler_frontend/ast/module_ast/finalization/finalizer.rs`, so a discarded branch never reaches failure classification.
- Observed: a catch whose eligibility needs the deferred private-call check is rejected when live but accepted in an inactive static-`if` branch. Example: `flaky(1, 2) catch then 0` where an infallible generic `flaky` returns its divisor, placed inside `if false:`. Debug and release both accept it. Syntax, type and immediate catch-eligibility checks still run while parsing, so only the deferred private-call check is lost. The same ordering exists on `main` (read from code, not re-executed there), so this is not a `bug-fixes` regression.
- Attempted fix (reverted, 2026-11): collect the discarded branch's deferred checks before selection and validate them in AST finalisation against the retained summaries, using a conservative Active/Unknown/Inactive call graph.
  - Five review rounds each found a false rejection, where an inactive branch rejected what the live form accepts. Each came from AST summaries that differ from live convergence:
    - trait-bound generic instances;
    - unmaterialised generic instances reached through ordinary callers;
    - recursion into the callable that owns the discarded region;
    - handler reachability through that owner (`helper` comparing two `probe` calls under a safety catch);
    - a caller with its own escaping failure that depends on the owner.
  - Making every such dependency `Unknown` also skips live rejections for inactive custom-error compatibility and assertion-message checks.
  - A scope-parenting slip in `create_branch` also leaked discarded `$safe_math` evidence into HIR (`inactive_static_branch_evidence_is_pruned_while_the_selected_branch_is_kept`).
- Investigate: exact verdicts need the live, pre-selection facts. Options:
  - compute failure summaries over both branches before static selection (changes summary ownership and ordering);
  - carry the deferred checks across the AST/HIR boundary and validate them after convergence as validation-only facts, which needs a decision on how this squares with "inactive code publishes no generated request, HIR, effect";
  - reuse the assertion-validation materialisation lane for discarded catches, subject to the same decision.

  `docs/docs/branching/statement-if.mtf` requires both bodies to be frontend-validated before a known `Bool` selects one, and `tests/cases/catch_and_inactive_branch_source_validation_rejected` already pins syntax and type validation in discarded branches. Add matching debug/release rejection cases.

### Binding a place into an option drops its alias provenance

- Found: shared call-operand capture work, 2026-11. Confirmed on `32c9c4208`; pre-existing.
- Where: Stage 6 local binding transfer for a `some` construction around a place load. Capturing the whole implicit `some` wrapper of a call operand in HIR exposed it, so `src/compiler_frontend/hir/hir_expression/calls.rs` binds only the load under the wrapper.
- Observed: with `holder ~= Holder({1})`, `maybe {I32}? = holder.items`, then `first = replace(~holder)` and `inspect(maybe, first)`, the program is accepted. Declaring `maybe = holder.items` instead rejects at `~holder` with `MOTH-BORROW-0007`.
- Investigate: whether option construction should carry the payload's alias roots into the bound local, and which option fixtures change verdict.

### Rooted in-memory template sources may not reach disk resources on Windows

- Found: template path simplification review, 2026-11. Unverified hypothesis from code reading; no Windows host was available.
- Where: `prepare_file_value_bundle` in `src/projects/html_project/moth_template/bundle.rs` passes the display path's parent to `SingleFileReferenceResolver`. Its constructor clones that path as the containment root, while `resolve_physical_target_cached` compares canonical targets against it in `src/build_system/create_project_modules/file_reference_resolution.rs`.
- Suspected: a normal drive path and the verbatim path from `fs::canonicalize` compare differently on Windows, so a sibling resource such as `[@logo.svg]` may fail containment. The Unix-only `rooted_in_memory_document_with_sibling_resource_uses_normalized_url_context` test passes an ordinary display spelling.
- Investigate: run the case on Windows. If containment fails, keep the lexical display identity separate and compare the canonical target, root and module-boundary probes in one spelling.

### Projected alias write targets keep the holder cell as a conservative identity

- Found: borrow-checker projected-alias corrections, 2026-11. Two parts with different origins: the fresh-holder rejection (`holder ~= Pair(...)`) predates this branch, while the value-backed rejection (`holder ~= same_pair(original)`) is a precision regression this branch accepts in exchange for soundness. The baseline accepted it only because its shared-access scan ignored projected write targets, the same gap that made scalar write-through unsound.
- Where: `mutable_alias_write_targets_from_expression` in `src/compiler_frontend/analysis/borrow_checker/transfer/access.rs`. A projected mutable alias targets the union of the holder's designated cells (the pre-correction identity) and the containing allocation roots observed at binding time. A freshly built allocation has no older root: its identity is encoded as the holder cell or as empty provenance, and that identity cannot be transported precisely through joins, whole-binding alias chains, calls or scope exits.
- Observed: `holder ~= Pair({1}, {0}); writer ~= holder.first; ~holder = Pair({2}, {3}); read = holder.first.length(); return read + writer.length()` is rejected with MOTH-BORROW-0003 even though `writer` observes the old allocation and the read observes the replacement. The value-backed form `holder ~= same_pair(original)` is rejected the same way when the rebound holder is read before the final writer read (`mutable_projected_alias_rebound_holder_while_writer_live_rejected`). Allocation-root-only targets accepted unsafe programs wherever the fresh alternative was lost: a join (`mutable_projected_alias_join_fresh_alternative_rejected`), a whole-binding alias transport (`mutable_projected_alias_join_alias_chain_rejected`), a loop back edge (`mutable_projected_alias_loop_back_edge_rejected`) and a scope exit (`mutable_projected_alias_scope_exit_conflict_rejected`). Those rejection cases are now pinned in debug and release. A projection that is only read after the rebind, with no live mutable alias, still passes (`projected_alias_survives_source_rebinding_accepted`).
- Investigate: represent a freshly built allocation as an explicit transported root, for example a generation carried with the projected referent, so targets can stay allocation-rooted through joins, alias chains, calls and scope exits. Then drop the holder-cell union and restore the accepted F1 shape.

### Registered package roots below the project root are rediscovered as project sources

- Found: namespaced exports follow-up F5 audit, 2026-11. Confirmed by code trace and a fixture artefact; pre-dates this branch. Needs a design decision; see Investigate.
- Where: the project source walk in `src/build_system/create_project_modules/source_tree_index.rs` does not exclude canonical roots already registered as source packages.
- Observed: a registered package directory inside the project root is also indexed as a project-local support module, so its authored warnings appear twice; a co-located package `@entry.moth` could enter the project graph and become an active output. Directories at an exact registered prefix are also rejected as `EntryRootPackagePrefixCollision` (`src/vendor/lib` registered as `@vendor/lib`).
- Attempted fixes (reverted, 2026-11), both meant to implement the decision to exclude these roots from the project walk:
  - Skip-policy exclusion (registered canonical roots dropped from every walk). The folder vanished from consumers that still need it:
    - file values and bounded single-file provider imports lost the package boundary;
    - single-file prefix probing missed collisions;
    - case-only siblings were dropped;
    - synthetic fallback admitted package-private files;
    - descendant scans followed directory cycles;
    - first-error order changed.
  - Package-owned identity marker (root kept as a non-compiled identity with a private boundary key). Remaining divergences:
    - a `$export` route from the marker facade reaches an unfinished slot (internal error);
    - a package registered at its own folder prefix (`src/lib` as `@lib`) reports `MOTH-IMPORT-0006`;
    - self-match probes hide later real collisions;
    - single-file mode accepts the marker's normal facade and binds where the existing code reports ambiguity;
    - reserved-root diagnostics depend on the mode;
    - a package root symlink into its own module is rejected;
    - nested package validation order changes.

  The root sits inside the project tree, so it interacts with every Stage 0 consumer: routes, namespaces, reserved roots, single-file inventory, symlink validation and package indexing order.
- Investigate: decide the ownership model before implementing. Options:
  - reject a registered root inside the project walk with a typed configuration diagnostic (smallest; disallows vendoring inside `src`);
  - split module identity from compile-graph membership (ModuleRootTable keeps package roots for privacy, the graph holds project modules only), which needs a Stage 0 contract change for dense `ModuleId`;
  - keep the identity marker, but define each Stage 0 consumer's behaviour for marker roots explicitly first.

### Unused generic function bodies accept standalone `$in` helpers

- Found: runtime template helper escape fix review, 2026-11. Confirmed by probes on this branch and pre-dates the fix.
- Where: generic function body validation. A generic function's body is finalized only when an instance is materialised, so an unused generic body never reaches the final-value helper rejection in `normalize_expression_template_node`.
- Observed: `render type T |value T| -> String: return [$in style: [: red]];` with no call is accepted, while `result = render("x"); ~[:[result]]` reports MOTH-SYNTAX-0022 at the helper. The same split occurs for a runtime-dependent helper: `render type T |value T, x String| -> String: return [$in style: [x]];` is accepted while unused and rejected once instantiated.
- Investigate: validate the authored generic body once before instantiation or materialise every generic body for validation without publishing an instance. The helper shape is not type-dependent, so a pre-instantiation validation pass may suffice. Check that it does not reject generic bodies that are valid only under an instance's type arguments.

### A generic fallible body cannot construct the built-in `Error`

- Found: const C4 ordinary-call controls, 2026-11. Reproduced on the retained pre-C4 compiler.
- Where: referenced built-in types surviving generic body materialisation into HIR.
- Observed: `choose type T |value T, fail Bool| -> T, T, Error!` returns `Error("selected failure")` with `return!` on the failure branch, and `value, value` on success. `left, right = choose(1, false) catch: then 2, 3;` fails with MOTH-INFRA-0001, "Unresolved struct 'Error' during HIR lowering", even though the call selects success.
- Investigate: why the generated body does not carry the canonical built-in `Error` constructor. Passing a concrete `Error` into a generic `E!` parameter does not reproduce the missing layout.

### Imported const template helper defaults lack a donor `$in` label

- Found: runtime template helper escape fix verification, 2026-11. Confirmed by a two-module probe and pre-dates this branch.
- Where: `fold_signature_default` in `src/compiler_frontend/ast/statements/functions.rs` validates the rebuilt default template, and `PublicConstTemplate` in `src/compiler_frontend/folded_value.rs` carries no donor `$in` site. The primary diagnostic correctly points at the importing reference because the stored const insert is legal in its donor, but there is no related label at the authored directive.
- Observed: `helpers/utils.moth` declares `insert #= [$in style: [: red]]`, `helpers/@mod.moth` exports `@utils insert` and `@entry.moth` uses `@helpers insert` as `render |value String = insert| -> String`. The compiler reports one MOTH-SYNTAX-0022 on the `insert` reference in the default at `@entry.moth:3:24`. It does not point to the authored `$in` at `helpers/utils.moth:2:5`.
- Investigate: carry diagnostic provenance for the donor `$in` site on public const templates, separate from semantic equality and fingerprints. Attach it as a related label and keep the primary at the invalid use site. The fallback to the use-site span is correct when no authored site is available.

### Multi-bind through a mutable alias is rejected at runtime

- Found: const multi-return phase, 2026-11. Confirmed by a runtime-only probe; pre-dates this branch.
- Where: HIR borrow checking of a multi-bind whose existing target is a mutable alias. The hidden result temporary is read while the alias is still live.
- Observed: in an ordinary function, `base ~= value + 0`, `view ~= base`, `~view, extra = pair(3)`, then `seen = view * 10 + extra` reports MOTH-BORROW-0003 at the multi-bind: "Cannot read `__hir_tmp_2` while mutable alias `view` is still needed later". The docs say updates through mutable aliases write through to their referents. The same body in a const function evaluates and writes through (`base` becomes 3), so const and runtime acceptance diverge. The diagnostic also exposes a compiler temporary name.
- Investigate: the result temporaries are fresh values and should not conflict with the alias. Check how multi-bind lowering orders the temporary reads against the alias write, and keep generated names out of user diagnostics.

### Ordinary struct construction bypasses an immutable parameter's access

- Found: const storage C1 controls, 2026-11. Confirmed by executing the emitted JavaScript. Independent of const execution and the existing-target multi-bind issue.
- Where: ordinary aggregate construction and projected mutation validation. A writable aggregate must not grant mutation of a stored read-only referent.
- Reproducer:

  ```moth
  Box = | child {I32} |

  marshal |items {I32}| -> I32:
      box ~= Box(child = items)
      ~box.child.push(2)
      return box.child.length()
  ;

  observe || -> I32:
      source ~{I32} = {1}
      observed = marshal(source)
      return observed * 10 + source.length()
  ;

  ~[:[observe()]]
  ```

- Observed: the compiler accepts the program and renders `22`. The push writes through to the caller's allocation. Direct mutation through a fresh result of `identity(items)` instead receives `MOTH-BORROW-0007`.
- Expected: reject mutation of the stored immutable referent at the push. Still allow replacing `box.child` and mutating independent storage introduced with `copy`. Investigate how ordinary borrow validation preserves permission through aggregate-retained edges.

### Const interpreter lacks generational access and complete reference identity

- Found: const multi-return phase, 2026-11. Confirmed on the Phase 3 binary. The owner has since approved dynamic const access validation instead of runtime borrow checking.
- Where: const execution frame bindings, mutable alias refresh, projection handling and call/result delivery.
- Observed on the earlier binary: `bump #|value I32| -> I32: base ~= value; ~base = base + 1; return base;` compiled and folded despite its immutable parameter. The C3 checks now reject this and executed stale references inside const evaluation. Multiple overlapping mutable aliases and checks restricted to executed paths are intentional.
- Still open: verify owned graph publication without weakening ordinary runtime access, then run the integrated C1-C5 gate. Runtime alias provenance and the immutable aggregate permission bypass remain separate BC-06 work. Do not introduce validation-only HIR.

### Retained stale paths can make the next output manifest invalid

- Found: output-publication Correctness audit, 2026-11, at `d6b323082777e73663c8eacd6e03852f97d7e769`. Confirmed by a concrete source trace; the filesystem regression has not been executed.
- Where: `src/build_system/output/manifest.rs`: `remove_manifest_tracked_stale_artifacts`, `finalize_output_cleanup`, `write_build_manifest` and `parse_manifest_paths`. The current output batch is checked by portable identity in `writer.rs`, but finalisation combines managed and retained paths using native `PathBuf` equality. The reader rejects duplicate ASCII-case-folded output identities.
- Observed by trace: on a case-sensitive filesystem, start with a valid HTML dev manifest owning `page.html`. Replace that file with a directory (a stale non-regular node the cleanup must retain), then publish managed files `PAGE.html` and `removed.html` under the same owner. The new destinations are valid and distinct. The old directory is not a current managed path, so cleanup retains `page.html`. Finalisation extends the current path set with it and writes both case spellings, which the next read classifies as `RecoverableWithOwner(InvalidMetadata)`. A third build dropping `removed.html` cannot perform normal stale cleanup and loses that file's tracking when it rewrites the manifest. This violates the build output ownership and portable manifest identity invariant. Existing `failed_stale_deletion_remains_owned_in_next_manifest` and `case_variant_manifest_paths_enter_recoverable_mode_with_owner` in `src/build_system/tests/build_cleanup_tests.rs` test the two sides separately.
- Investigate: reproduce through the existing writer/cleanup harness on a case-sensitive temporary filesystem, including the third build. Establish the ownership policy for a retained native path whose portable identity conflicts with a new managed path, then enforce it before publishing a self-invalidating manifest. Do not delete a directory, guess that case variants are the same native file or silently drop a retained ownership record. A demonstrated pre-publication rejection or a valid ownership-preserving manifest representation would disprove the faulty trace; current batch-only collision checks do neither. Preserve normal case-only renames where the stale file is successfully removed, foreign-owner rejection and non-regular-node retention.

### JS runtime Error location and trace metadata is never populated

- Found: 2026-12 audit sweep (AUD-0031 lead, confirmed by its verifier). Static trace; not executed.
- Where: the only setters of `__moth_location` and `__moth_trace` are the four unreferenced helpers in AUD-0031-F01. Readers are `src/backends/js/emitter.rs:203`, `src/projects/html_project/js_path.rs:568` and `src/projects/dev_server/dev_client.rs:143`. `docs/docs/progress/@entry.moth:705` says hidden location/trace metadata remains backend-internal.
- Observed: generated JS never sets either field, so entry-failure reporting and the dev client always read `null` and runtime failures show no source location. The progress row overstates current behaviour.
- Investigate: confirm with a fallible-entry HTML-JS probe. Decide whether JS error-location propagation is accepted design, then either populate the field from lowering or remove the readers, the dead helpers and the status claim together.

### Generated functions without a configured name get no JS symbol

- Found: 2026-12 audit sweep (AUD-0029 lead). Unverified.
- Where: `build_function_symbols` in `src/backends/js/symbols.rs:68-80`.
- Observed: a generated function with no configured name hits `continue`, while origin and private functions fall back to a synthesised name. The gap only surfaces later as a `function_name` failure. Each function also does a linear `.find` over the identity maps.
- Investigate: decide whether a missing generated name is a proven-impossible state (`compiler_bug!`) or should follow the same fallback.

### JS structured lowering omits plain `Relational` patterns and silently falls back on non-option scrutinees

- Found: 2026-12 audit sweep (AUD-0029 lead). Unverified.
- Where: the structured-lowering pattern allow-list in `src/backends/js/js_function.rs:724-733`; `lower_match_arm_condition` in `src/backends/js/js_statement.rs:1285-1288`.
- Observed: `HirPattern::Relational` is supported by `lower_match_arm_condition` but absent from the allow-list, so those matches always take the dispatcher. Separately, an `OptionValue` arm whose scrutinee is not an option type uses `.unwrap_or(value_type)` instead of treating the state as a broken invariant.
- Investigate: check whether the omission is intentional, and whether HIR validation guarantees an option scrutinee (then use `compiler_bug!`).

### HTML builder output collisions are compared by exact path

- Found: 2026-12 audit sweep (AUD-0037 lead). Unverified.
- Where: `build_backend` in `src/projects/html_project/html_project_builder.rs:203` and `:308-327`; `reserve_identity` in `src/projects/html_project/resource_output_plan.rs:234-236`.
- Observed: duplicate page and artefact detection uses an exact `PathBuf` map, while resource conflicts use the case- and separator-insensitive `OutputPathIdentity`. `reserve_identity` lets colliding builder paths through with `or_insert`.
- Investigate: whether the output writer or manifest rejects case-colliding builder outputs. If not, reproduce with nested `About/` and `about/` modules. Related: [Retained stale paths can make the next output manifest invalid](#retained-stale-paths-can-make-the-next-output-manifest-invalid).

### The project record schema preserves unknown fields

- Found: 2026-12 audit sweep (AUD-0041 lead; AUD-0041-F04 depends on it). Unverified.
- Where: `compiler_project_record_schema` in `src/builder_surface/definition.rs:291` uses `UnknownFieldPolicy::Preserve`; unknown fields reach `extra_project_fields` (`src/build_system/project_config/validation.rs:412-420`) and are published through `create_project_modules/config_boundary.rs:347`.
- Observed: `docs/docs/project-structure/project-config.mtf` and `docs/build-system-design.md` (`Project record`) say arbitrary fields and misspellings are rejected and only predefined fields are published through `@project`.
- Investigate: author `project #= (name = "x", metadata = "y")` and check acceptance and `@project` visibility, then route the conflict to the canonical owners.

### The HTML resource planner re-walks resource unions to collect spans

- Found: 2026-12 audit sweep (AUD-0041 lead). Redundancy lead outside the audited areas.
- Where: `src/projects/html_project/resource_output_plan.rs:540-584` against `append_reachable_resource_uses` and `append_const_fragment_resources` in `src/build_system/resource_unions.rs`.
- Observed: the planner repeats the reachable-use and const-fragment walks because the union stores no spans.
- Investigate: whether the union should carry the spans its only consumer needs, or the walk should be shared.

### `ExternalWasmLowering` is never constructed

- Found: 2026-12 audit sweep (AUD-0033 lead; linked to AUD-0033-F03).
- Where: `src/compiler_frontend/external_packages/definitions.rs:82-86` and the Wasm arm of `has_backend_lowering` in `src/backends/external_package_validation.rs:74-76`.
- Observed: no external function sets `lowerings.wasm`, so Wasm external-package validation rejects every reachable external call and the enum is a placeholder.
- Investigate: remove the enum with AUD-0033-F03 or keep it explicitly for phase 8 of the queued HTML/Wasm plan.

### The Wasm emitter guesses a function's entry block

- Found: 2026-12 audit sweep (AUD-0035 lead; AUD-0035-F04 was rejected as plan-owned, this correctness concern remains). Unverified.
- Where: `determine_entry_block` in `src/backends/wasm/emit/functions.rs:200-256`.
- Observed: LIR has no entry field, so the emitter picks the block with zero predecessors and otherwise the smallest block id. If the HIR entry is a loop header with a back-edge, the fallback may not choose the entry.
- Investigate: check whether HIR guarantees the entry has no predecessors and the lowest id on both whole-module and selected-block paths, then build a function whose first block is a loop header.

### Dev server serves `.htm` pages a report client that can never report

- Found: 2026-12 audit sweep (AUD-0039 lead). Low impact.
- Where: `src/projects/dev_server/http.rs:675-702` treats `.htm` as HTML and injects the report-capable client; `is_known_entry` in `src/projects/dev_server/static_files.rs:78-81` admits only `.html`.
- Observed: runtime reports from `.htm` pages always get 409.
- Investigate: whether `.htm` should be an entry or receive only the reload client. Separately confirm whether the SSE stream needs `Access-Control-Allow-Origin: *` (`sse.rs:85-91`) when the dev protocol is same-origin.

### Single-file discovery counts local files as source-package clauses

- Found: 2026-12 audit sweep (AUD-0043 lead). Unverified.
- Where: `src/build_system/create_project_modules/discovery_traversal.rs:716-719`.
- Observed: the local-source `Queue` arm and the package-surface arm both increment `FrontendCounter::ResolvedSourcePackageClauseCount`.
- Investigate: the counter's intended meaning, and whether `module_inventory.rs:364`, `:388` and `:428` count consistently.

### Production files carry inline test modules

- Found: 2026-12 audit sweep (AUD-0043, AUD-0046, AUD-0054 and AUD-0060 leads). Test-placement lead.
- Where: `#[cfg(test)] mod tests` in `src/build_system/create_project_modules/source_discovery.rs` (about 290 lines) and `source_loading.rs`, with `build_project_path_resolver` in `project_roots.rs`. AUD-0046-F03, AUD-0054-F04 and AUD-0060-F05 file the same pattern formally in their areas.
- Observed: `AGENTS.md` and `testing.mtf` place focused tests in the module's test directory.
- Investigate: move these with a Tests audit rather than case by case.

### `SpanResolutionSources::span_within` may answer from the wrong identity domain

- Found: 2026-12 audit sweep (AUD-0049 lead). Unverified correctness suspicion.
- Where: `src/compiler_frontend/source/span.rs:281-298`, used by `hir/constraint_facts/analysis.rs` and `hir/hir_builder/metadata.rs`.
- Observed: after the frozen donor domain answers `false`, the same `SourceId` is re-resolved against the live build database and then inline. Source IDs are unique only within one domain, and the `bool` cannot distinguish "owned and not within" from "not owned", so a donor span could be judged against a different file.
- Investigate: build a sidecar donor span whose `SourceId` collides with a different live source and check whether evidence is wrongly discarded.

### Test-only source helpers are kept alive with lint suppressions

- Found: 2026-12 audit sweep (AUD-0049 lead).
- Where: `LineIndex::line_count` (`src/compiler_frontend/source/line_index.rs:44`) and `SourceSpan::resolve_with` with `ExtendedSpanResolver::for_source` (`src/compiler_frontend/source/span.rs:442-445`).
- Observed: these are used only by tests but are kept under unexplained `#[allow(dead_code)]` or `pub` rather than `#[cfg(test)]`.
- Investigate: apply the style guide's `Warnings and lints` rule.

### Diagnostic data-layout authority drifted from the record code

- Found: 2026-12 audit sweep (AUD-0045 lead). Documentation drift.
- Where: `docs/compiler-data-layout-design.md` (size table, `Extra-data indirection`, `Single diagnostic schema authority`) against `compiler_messages/diagnostics/extras.rs:60-71` and `labels.rs:140-149`.
- Observed: the authority describes a 28-byte `DiagnosticExtraRecord` without `primary_label` and four universal label roles. The code asserts 32 bytes, has the field and adds `CONST_CALL_SITE`.
- Investigate: confirm the change was approved and update the authority.

### Type display snapshots can render a raw `TypeId(N)`

- Found: 2026-12 audit sweep (AUD-0045 and AUD-0047 leads). Unverified.
- Where: `display_for_render` for `UnresolvedTypeId` in `compiler_messages/diagnostic_types/type_display_snapshot.rs:48-50`, `:306-321`; relied on by `render/payload.rs:135-137`; reachable when `prepare_draft` has no environment.
- Observed: data-layout `Snapshot algorithm` says renderers never fall back to printing an internal numeric ID.
- Investigate: whether any production capture passes no environment for drafts carrying types, and which side is right.

### Diagnostic capture paths with unproven string and path table domains

- Found: 2026-12 audit sweep (AUD-0045 leads). Unverified.
- Where: `capture_from_bag` in `compiler_messages/prepared_batch.rs:146-165`; `impl From<DiagnosticDraft> for PreparedFailure` in `compiler_messages/diagnostic_bag.rs:179-188`.
- Observed: `capture_from_bag` keeps a supplied path table without the pairing check `capture_with_required_paths` runs, so a later non-full `merge_snapshot` error becomes `compiler_bug!` (`boundary_accumulator.rs:805-808`). The `From` impl captures against a fresh empty `StringTable`, so any `StringId` fact would merge against the wrong table; text search found no callers through implicit `.into()`.
- Investigate: prove every `capture_from_bag` table is paired, and delete the `From` impl if it has no callers.

### Some diagnostic family facts have no production reader

- Found: 2026-12 audit sweep (AUD-0047 lead).
- Where: `UnknownNamespaceMember.namespace_kind`/`member_role`, `NestedDependencyTraversal.record_name` and `InvalidDependencyClause.clause_kind`; renderers discard them with `let _ =` in `render/declarations.rs:742` and `render/import_config.rs:1116`, `:1185`.
- Investigate: whether retaining facts only for test assertions is intended family policy.

### External-import lookup may be keyed by rendered path text

- Found: 2026-12 audit sweep (AUD-0053 lead). Unverified.
- Where: `src/compiler_frontend/module_compilation/service.rs:415-442` feeding `ExternalImportResolutionTable::resolved_imports_for_source_files` (`src/builder_surface/external_import_providers/resolution_table.rs:65-74`).
- Observed: imports are looked up by `render_portable` logical-path strings rather than `SourceId` or `PathId`, which may conflict with the rule never to key or compare with display text.
- Investigate: whether portable logical-path text is a sanctioned key here and who builds `entries_by_source_file`.

### Dependency path validation edge cases

- Found: 2026-12 audit sweep (AUD-0051 and AUD-0052 leads, plus a verifier lead). Unverified.
- Where: `resolve_provider_prefix_to_canonical_path` in `src/build_system/create_project_modules/discovery_provider_imports.rs:228-288`; `validate_dependency_case_sensitivity` in `src/compiler_frontend/paths/dependency_resolution.rs:111-184`; source-kind derivation in `src/compiler_frontend/paths/path_resolution.rs:287-303`; `CompileTimePathBase::EntryRoot` in `path_resolution.rs::resolve_path_base` and `discovery_provider_imports.rs`.
- Observed: provider prefixes call only `validate_dependency_boundary`, though the doc claims normal case rules apply. Exact component comparison would likely report a same-depth symlink alias as `CaseMismatch`. A `.moth` candidate symlinked to a non-source file would yield an `InfrastructureFailure` for user-authored layout. `EntryRoot` carries the entry root in one producer and a module root in the other, and the label feeds escape-reason selection.
- Investigate: wrong-case provider prefixes on a case-insensitive filesystem, a symlinked helper and a symlink to a non-source file in test projects, then check the failure-lane contract.

### Public interface publication assumes origin-sorted declarations

- Found: 2026-12 audit sweep (AUD-0055 and AUD-0056 leads). Unverified.
- Where: `PublicSemanticInterface::declaration` (`src/compiler_frontend/public_interface/model.rs:630`) binary-searches by origin; `validate_for_publication` in `interface_validation.rs` checks ordering only for call descriptors. `collect_reexport_bindings` (`export_projection.rs:891-902`) reads only `module_root_public_exports`, while its doc and `collect_binding_exports` read both maps.
- Observed: a constructor that does not sort by origin gets silent `None` lookups (`project_globals.rs` is correct only because name order matches origin order). Source-package re-exports targeting a same-module declaration may be dropped.
- Investigate: whether publication should enforce the sort, and whether source-package public exports need re-export bindings.

### `HirUnaryOp::Neg` is never produced

- Found: 2026-12 audit sweep (AUD-0057 lead).
- Where: `lower_unary_op` in `hir/hir_expression/operators.rs`; rejected in `hir/validation/expressions.rs:602`; still handled in `backends/js/js_expr.rs:574` and `hir/hir_display.rs:1455`.
- Investigate: remove the variant with its backend and display arms.

### HIR lowering side-table and index gaps

- Found: 2026-12 audit sweep (AUD-0057 leads). Unverified; the first is latent with no known reachable path.
- Where: `discard_unreachable_empty_block` in `hir/hir_statement/control_flow.rs`; `hir/hir_statement/match_captures.rs:61-110`; merge arguments in `hir/hir_expression/fallible/catch.rs`.
- Observed: discarding a block does not update `local_index_by_id` for locals in later blocks, which `local_type_id_or_error` and the multi-bind lookup at `hir_statement.rs:480` read. Match capture locals skip `map_local_source`, `bind_local_origin` and `map_ast_to_hir`. The catch success path defines merge temps without the Place-to-RValue materialisation that `ThenValue` applies.
- Investigate: whether a discard can follow local allocation in later blocks, whether capture diagnostics or provenance degrade, and whether a Place-kind success value can reach a merge argument.

### `NeverCall` span attribution may differ between constraint walks

- Found: 2026-12 audit sweep (AUD-0059 lead, raised with AUD-0059-F04). Unverified.
- Where: `attributed_terminator_span` (`hir/constraint_facts/analysis.rs:460-478`) uses the block span for non-`Invoke` terminators; `WalkScope::terminator_attribution` (`:752-758`) and `visit_call_targets` (`:873`) use `side_table.terminator_span`.
- Observed: one authored `NeverCall` could count as inside a `$safe_math` or `$infallible` statement region for witness selection and containment but outside it for the live trap walk. Verification also matches witnesses by span.
- Investigate: a fixture whose Never call has terminator and block spans on different sides of a region edge.

### Oversized selected snapshots may reach span-builder adoption as an internal failure

- Found: 2026-12 audit sweep (AUD-0061 verification lead). Unverified; needs a reproduction test.
- Where: the project discovery-failure (`src/build_system/create_project_modules/compilation.rs:3249`) and project check-only (`:3354`) retention tails, and the package check-only tail (`:2633`).
- Observed: the two project tails adopt pending span builders without first discarding builders for snapshots rejected as too large, and `adopt_pending_span_builders` raises `compiler_bug!` for a pending builder whose source was not retained. The package tail skips adoption when retention fails and relies on `finish` reporting "pending span builders escaped source finalization", so a size-policy rejection may surface as an infrastructure failure rather than the size diagnostic. AUD-0061-F01 files the divergent tails as redundancy.
- Investigate: select an over-limit snapshot on each path and check the reported lane.

### Stale comments found outside audited Comments areas

- Found: 2026-12 audit sweep (leads from several Redundancy and Style runs and their verifiers). Each was observed against current code unless marked.
- Where and observed:
  - `src/backends/js/symbols.rs:1-4` describes indexing published local mutability; no such code exists.
  - `src/backends/wasm/hir_to_lir/expr.rs:44-45` says unsupported expression kinds return structured errors; the arms use `compiler_bug!`.
  - `src/backends/wasm/hir_to_lir/function.rs:248-249` justifies scanning for blocks by non-compacted ids (unverified).
  - `src/backends/tests/backend_feature_validation_tests.rs:1016` cites a retired "D5" decision label.
  - `src/build_system/build.rs:1529-1551` gives `PackageAssembly` an `allow(dead_code)` reason that `src/builder/host_requirements.rs` contradicts.
  - `src/compiler_frontend/module_compilation/artefact.rs:36-42` describes two `Module` lanes; there are three and the named facts live in `ModuleCompilerMetadata`.
  - `src/compiler_frontend/module_compilation/generated/mod.rs:13-21` omits `constraint_convergence`.
  - `src/compiler_frontend/module_compilation/service.rs:1015-1021` says finalization joins the `CallableSeed` table; it reads draft declarations and HIR `function_ids_by_origin`.
  - `src/compiler_frontend/compiler_messages/diagnostics/labels.rs:570` says secondary-label spans are `None` for foreign sites; `store.rs:203-205` keeps them. `diagnostic_token.rs:169-172` points production callers at a test-only constructor, and `:196-197` claims a hand-written list is descriptor-derived.
  - `src/compiler_frontend/paths/path_resolution.rs:59-64` cites `single_file.rs:275-277`; the production call is `source_discovery.rs:360`.
  - `src/compiler_frontend/build_config.rs:1624-1627` says fixed project fields are authoritative; no production path supplies fixed facts (see AUD-0061-F03).
  - `src/compiler_frontend/public_interface/trait_projection.rs` (around `:75-80`) says `DirectTraitProjection` indexes trait roots by public name; the code keys them by defining name, and `new()` repeats the claim (related to AUD-0055-F07).
  - `crates/lappet/src/runtime/resource.rs:169-174` calls a `ResourceTable::get` borrow conflict unreachable; a crate-private host function calling `get` inside `with_access` reaches it and is misreported as `NotLive` (low value).
- Investigate: fix in a Comments task for the owning area, or in the change that next touches each file.
