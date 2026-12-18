# AUD-0162: Template receiver and replay performance

- State: `complete`
- Kind: `Performance`
- Area: `frontend.ast.template_receiver_replay` - Phase 6 changes from bracket and decorator intake through pending and applied receivers, immediate insert routing, slot layout and projection, formatting, TIR preparation, overlay normalisation and owned runtime handoff. Includes changed scheduling, capacity, diagnostics, tests and immediate HIR consumers. Excludes portable publication, folded maps, borrow convergence and independent splice aliasing.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `e58c867264..267827cb9a`. `just validate` passed (9,052 Moth library tests and 4,351 project outcomes), as did 931 focused tests with `benchmark_counters`, 553 template outcomes and `just test-honesty-audit`. Serial debug checks, not release qualification.

## What was inspected

Followed changed head and bracket intake, `child_decorators.rs`, `tir/{construction_output,preparation,slot_layout,slot_plan,subtree_copy,expression_overlays,handoff_materialization,wrapper_sets}.rs`, `template_slots/runtime_plan/{mod,sites,tests/sites_tests}.rs` and their changed consumers in finalisation and marker replay. Compared `template-stress`, repeated slots, runtime loop, literal, ordered and depth, width and repeated-site controls at 4, 8 and 16.

## Authorities read

Benchmark README, compiler architecture, Stage 4 and B19–26.

## Existing findings and active plans checked

The Phase 6 plan, audit guide and kind checklist apply. The coverage log marks the adjacent Phase 4 and 5 scopes stale. The open findings, completed reports and bug queue were checked against this boundary. AUD-0116 and AUD-0139 do not cover conditional set lifetime. Borrow convergence and independent splice aliasing are separate work.

## Findings

### AUD-0162-F01: Resolve an identical conditional set once per plan

- State: `closed`
- Kind: `Performance`
- Disposition: Candidate accepted. Reuse the existing set resolution map within its owning plan only. Fixed and independently verified. The plan builder resolves one conditional set for both sites. Four distinct attachments retain both plan-qualified named markers. The old site-local map published new wrapper roots. No speedup claim.

#### Evidence

`template_slots/runtime_plan/sites.rs:103–166,531–598` starts a fresh set map per placeholder. A repeated set can regenerate the same named markers, derived roots and overlay context before set interning. The sibling regression at `tests/sites_tests.rs:1202` uses one site.

#### Counter-explanation tested

Occurrence-specific render roots cannot be shared. Resolution itself consumes the exact set and immutable plan sources, not the site. Each source marker remains qualified by plan and source, and attachment still happens at the occurrence.

#### Violated contract or cost

Unmeasured repeated schema walks and derived records for shared conditional sets.

#### Root owner

`RuntimeWrapperSitePlanBuilder` owns one application and already retains prepared wrapper references.

#### Suggested correction

Move the existing resolution map to that same lifetime. Do not memoize individual site roots or share between applications.

#### Fix scope and preserved invariants

Keep distinct occurrences and sources, named fallback selection, contexts, fresh opt-out and wrapper order.

#### Required validation

Use two actual placeholders with two sibling sources, verify shared resolved set and distinct replay roots. Run site, handoff and template controls.

#### Linked findings

None.

## Checked and clean

Single-thread debug `cargo build --locked -p moth --bin data_layout_memory_probe --features detailed_timers,data_layout_memory_probe`, then `target/debug/data_layout_memory_probe <entry>` once warm and five interleaved samples per input, Phase 6 entry versus this revision. At depth 16, preparation visited 2,162,544 then 1,129 nodes. Median AST emit was 670.166 then 2.176 ms and finalisation 367.095 then 0.909 ms. Both kept 32 copies and 118 owned nodes. Preparation now walks the owning plan rather than re-entering it for each site. Width visits remained 52, 92 and 172. Loop peak fell 2,793 bytes, stress rose 1,248. No general memory claim.

## Limitations

Stage counters and matched debug medians only. No release estimate or proposed speedup. Different supported preparation views and source scans are not evidence for another cache.

## Verification

Independent review checked the original witness, changed owner and consumers. Focused Rust and template checks passed, as did `just validate` and `just test-honesty-audit`. This is feature-branch evidence, not release qualification. The independent test used two render sites. Matched debug probes for repeated slots, loops, ordered receivers and depth/width/repetition 16 retained their visit, copy and owned-node counts.
