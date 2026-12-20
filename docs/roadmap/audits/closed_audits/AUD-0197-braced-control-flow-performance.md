# AUD-0197: Braced control flow — Performance

- State: `closed`
- Kind: `Performance`
- Area: `frontend.braced_control_flow` - Braced signatures, decisions, iteration, scopes and catches, channel syntax, constant evaluation and source migration.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `8978f348b7` against `d0664b8289`. `just validate` passed with 10,252 Rust outcomes, 4,409 project outcomes and clean docs. `just test-honesty-audit` found no hard violations.

## What was inspected

Retained delimiters, binding discovery, initializer capture, header_dispatch, file_parser, lexer newline storage, statement dispatch, template preparation and required evaluation. Frontend paths below are relative to `src/compiler_frontend/`. The review followed the changed control-flow boundary, not all behaviour of each consumer.

## Authorities read

AGENTS, the audit guide and Performance checklist, report schema, style, testing and validation guidance, language cheatsheet, compiler invariants, Phase 9 of the syntax plan, progress and the routed language references for the inspected controls.

## Existing findings and active plans checked

Compared the open findings and bug queue, the audit log and prior Phase 8B Performance audit AUD-0190. Phase 10 owns unified fields and Phase 12 the remaining names. Neither supersedes these findings.

## Findings

### AUD-0197-F01: Scan newline runs once

- State: `closed`
- Kind: `Performance`
- Evidence and cost: utilities/token_scan.rs:362,1229,1738. Retained delimiters, initializer and local-target scans repeatedly look through the same suffix of comment-separated newlines.
- Counter-explanation tested: The lexer collapses whitespace but preserves individual comment terminators. N consecutive rows cost N(N+1)/2 lookahead visits when each starts a fresh walk.
- Root owner and correction: Reuse the follower for the current run only. Preserve authored rows and exact ranges.
- Validation: Check callable, entry and constant continuations with 16, 64 and 256 comments, CRLF, header and token tests. This is structural evidence, not a timing claim.

## Checked and clean

Signature ranges and balanced bracket capture reuse existing facts. Required execution moves prepared blocks and dependencies through waits. Numeric initializer completion shares the existing release path.

## Limitations

Static inspection of the changed boundary and selected callers, not an exhaustive corpus audit, runtime Channels, future Custom Types or full target qualification.

## Resolution and verification

Bound newline lookahead to the current run. There is no persistent cache or token loss. The selection side table stores projection identities once. Mutable accesses read their block index; nested guards retain enclosing protections. Matched local debug CLI `moth check <project> --terse`: one warm-up, then five alternating samples of each binary. At 256 separate comment lines, medians in milliseconds were callable 26.29 to 24.54, entry 25.69 to 23.41, constant 26.76 to 23.97. At 16 and 64 lines the absolute median differences were at most 1.22 ms. Each project placed comment rows between local definition and read or between `1 +` and `2`. These small checks establish workload parity, not a production speed claim.

Proof9Scan and FinalScanProof reviewed the relevant correction paths. Cover9Code completed supplemental inspection on the expanded boundary. Accepted findings were fixed and verified at `e1bdf6f9bd`. See the [completed audits log](../../completed_audits_log.md) for integration checks and exclusions.
