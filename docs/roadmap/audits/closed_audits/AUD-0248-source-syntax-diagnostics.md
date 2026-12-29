# AUD-0248: Source syntax diagnostics

- State: `complete`
- Kind: `Diagnostics`
- Area: `frontend.source_syntax_diagnostics` - Ordinary Moth tokens and literals through non-generic functions, bindings, braced statement `if` and loop headers, recovery and rendered sites.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: Clean isolated `work` checkout at `45c0d2712e40f18f6edbc905ac035a522d14a314`. `git rev-parse HEAD` matched published `refs/heads/main` from `git ls-remote origin refs/heads/main`. No prebuilt compiler, local gate result or known failure specific to this boundary was found. The audit was static. The subsequent reproduction is recorded below.

## What was inspected

I followed selected malformed inputs from the first failing branch to the typed draft and the rendered message. All seven candidates concern rejected input. The most consequential cases give invalid repair advice or move the primary site into an unrelated part of the source. I found no recovery or failure-lane defect in the paths sampled.

The following inventory names the files read in whole or in relevant excerpts. Rust paths are relative to `src/compiler_frontend/` unless marked as repository paths. Below, `diagnostics/` and `render/` abbreviate the two directories under `compiler_messages/`.

- Token boundaries, operator and marker dispatch, numbers, strings and characters in `tokenizer/{mod,lexer,numeric,stream,schema,text_modes}.rs`. Numeric grammar context in repository file `crates/moth-lexical/src/numeric/parse.rs`.
- File preparation, header classification, signatures and binding shells in `headers/{mod,file_parser,types,parse_file_headers,top_level_classifier,header_dispatch}.rs` and `declaration_syntax/{mod,declaration_shell,signature_members}.rs`.
- Cursor windows, statement markers, ordinary bodies, initialisers, loop suffixes and recovery in `utilities/token_scan.rs`, `ast/{mod,cursor,module_ast/emission/emitter}.rs`, `ast/statements/{body_dispatch,body_symbol,declarations,branching,diagnostics,if_headers,match_arm_boundaries,loops,loop_headers}.rs` and `module_compilation/options.rs`.
- Family definitions, keys, source transport and presentation in `diagnostics/{mod,draft,reason_keys,prepared,freeze,compaction,view}.rs`, `diagnostics/families/{token_lexical,choices_control_flow,generics_traits_api}.rs` (only the ordinary signature family in the last file) and `render/{mod,context,subject,payload,syntax,declarations,control_flow,terse,terminal,dev_server}.rs`.
- Assertion context in `tests/parse_support.rs`, `tokenizer/tests/lexer_tests.rs`, `declaration_syntax/tests/signature_return_contract_tests.rs`, `ast/tests/parser_error_recovery_tests.rs`, `ast/statements/tests/{function_parsing_tests,loop_parsing_tests,branching_tests}.rs` and `render/tests/{family_render_tests,source_snapshot_tests}.rs`.
- Repository fixtures and harness context in `src/compiler_tests/mon_syntax_parity/{support,strings}.rs` (Moth source assertion only), `tests/cases/manifest.toml` and `tests/cases/{loop_invalid_bindings,diagnostic_recovery_independent_bodies,diagnostic_recovery_module_limit_one}/{input/@entry.moth,expect.toml}`.

## Authorities read

- `AGENTS.md`, `index.md` for navigation, `docs/roadmap/{audit-guide,audit-log,audit-kinds/README,audit-kinds/diagnostics,audits/README}.md`, `docs/developer-docs/style-guide/{style-guide,testing,validation}.mtf`, `docs/moth-formatter.md`, `docs/docs/cheatsheet/moth-language-cheatsheet.mtf` and `docs/developer-docs/language/overview.mtf`.
- Canonical language sections under `docs/docs/` in `language-overview/{blocks-and-statements,strings-and-characters}.mtf`, `numbers/{numeric-literals,operators}.mtf`, `bindings/{bindings,mutable-bindings}.mtf`, `functions/{function-declarations,parameters-and-defaults}.mtf`, `errors/error-returns.mtf` (signature contract), `branching/{statement-if,pattern-matching}.mtf`, `loops/{conditional-loops,range-loops,collection-loops,loop-control}.mtf` and `directives/directives.mtf` (source attachment and operands).
- `docs/compiler-design-overview.md` on architectural invariants, diagnostics and identity, Stages 1 and 2 and Stage 4 ordinary-body recovery. `docs/compiler-data-layout-design.md` on exact UTF-8 spans, token projections, failure lanes, schema, labels and frozen reports. `docs/build-system-design.md` on invariants, preparation, graph outcomes, budgets and command ownership.
- `docs/docs/progress/@entry.moth` on implemented syntax, text escapes, known character diagnostic cleanup and ordinary-body recovery. `docs/roadmap/roadmap.md` for sequencing.

## Existing findings and active plans checked

Checked `docs/bug-reports.md`, `docs/roadmap/{open-audit-findings,completed_audits_log}.md`, `docs/roadmap/plans/{ci-and-open-audit-remediation-plan,bad-diagnostics-log}.md` and relevant report or resolution entries. Open AUD-0045 through AUD-0047 concern diagnostic implementation and redundancy. The renderer round trips in AUD-0047-F05 do not address the ordinary loop examples below.

Checked earlier lexical and header work (AUD-0005, AUD-0017 through AUD-0019), slot remedies (AUD-0189), braced controls and captures (AUD-0196, AUD-0203), placement, fixture and receiver work (AUD-0217, AUD-0224, AUD-0231) and recent closeout AUD-0240. The slot repair is linked under F01. The progress matrix acknowledges character diagnostic cleanup generally. I found no open tracker for the specific source cases below.

## Triage and reproduction

All seven were reproduced on the local generics candidate after `00bc477be3` with `moth check --terse` on the report examples. F01 printed `/item, index/` at 1:19. F02 blamed 1:20 and 1:23 and also reproduced with `T!, T` and `T!, Error!` in generic heads. F03 advised adding an arm at 4:9. F04 quoted `1.2`; F05 named `=` at the marker's 1:7. F06 asked for a closing pipe at 1:28, and F07 gave only the title at 1:10. The original evidence below describes the audited revision. The approved corrections change diagnostic sites and explanations only, not accepted source syntax.

## Resolution and independent verification

F01–F07 closed after reproduction and correction. The shared loop and decision messages now preserve valid remedies in terse and human output. Signature diagnostics use the offending return type and label the earlier error slot on duplicates. The scanner reports the extra dot, the malformed marker and the failed character boundary. Accepted syntax and the independent MON reader are unchanged.

Fresh review cleared F01–F05 and F07. F06 remained open until additional `extra by 2` and `|item| is none` witnesses reported the first unexpected token. A second reviewer verified those corrections and the valid predicate control. The focused Rust gate (1,268 tests) covered lexical, parser, recovery, layout, rendering and MON source parity cases. `moth check --terse` on all seven examples confirmed the repaired sites and messages. In report order the primary positions were 1:19, 1:7 and 1:15, 4:9, 1:12, 1:7, 1:22 and 1:12. The two malformed generic return variants point at 1:11 and 1:15. Both `loop_invalid_bindings` and `loop_invalid_collection_source` passed in the joined case run.

## Findings

The original candidates are in impact order. Wording in **Evidence** follows the baseline source, with no captured command output. Each input stands alone in `example.moth`. To reproduce, use `moth check example.moth --terse` and `moth check example.moth` with the default target. These errors precede target lowering. The focused entry points are `tokenize_source_error` (`tokenizer/tests/lexer_tests.rs:86`) for lexical failures and `parse_single_file_ast_diagnostic` (`tests/parse_support.rs:591`) for declarations and statements.

Ranges are zero-based half-open UTF-8 byte offsets in the illustrated file. Positions are one-based line and column at the primary start. Synthetic root fixtures can assert the bytes directly. No example below carries a related label or separate guidance. F07 has only a title. Suggested corrections illustrate the constraint and require separate triage.

### AUD-0248-F01: Terse loop advice replaces binding pipes with slashes

- State: `closed`
- Kind: `Diagnostics`

#### Evidence

`f {: loop 0 to 10 i, index {} }` selects `MOTH-SYNTAX-0029`, `invalid_loop_header.bare_dual_binding` at `i`, `[18,19)` (1:19). The shared message is “Loop bindings must use `|item, index|` form.” The terse message becomes “Loop bindings must use `/item, index/` form.”

`ast/statements/loops.rs:423–475,538` bounds the header. `ast/statements/loop_headers.rs:357–361,462–476,505–549,972–1060` recognises the bare pair after the range, validates the prefix and selects the first name. `diagnostics/families/choices_control_flow.rs:166–274,643–652,758–774` stores the reason via `invalid_loop_header`. See `diagnostics/reason_keys.rs:1184–1206`. `render/syntax.rs:724–729,770–821` puts pipe examples directly in the message for bare single and dual bindings, bindings on a conditional loop and a non-collection source. `render/payload.rs:193–203` selects that message. `render/terse.rs:93–135` replaces every pipe with a slash.

#### Counter-explanation tested

Sanitisation protects the five fields. A reversible escape or a supported slash binding would make this advice usable. The field contains literal slashes and `tokenizer/lexer.rs:481–498,894–896,1080–1130` treats `/` as an operator here. `/item` even lacks the required spacing. Range and collection bindings use vertical bars.

#### Violated contract or cost

Following the terse correction creates another syntax error. The presentation contract requires a supported remedy in each format.

#### Root owner

The ordinary loop messages in `render/syntax.rs` already have the right typed facts.

#### Suggested correction

Use delimiter-safe prose such as “Enclose both loop names in vertical bars and separate them with a comma.” Put `|item, index|` in human-readable guidance. Apply the same distinction to the other affected reasons, keeping the condition or range advice specific to each one.

#### Fix scope and preserved invariants

Keep `MOTH-SYNTAX-0029`, reason keys, type detail, five fields and sanitisation. Avoid parsing rendered strings or changing the protocol.

#### Required validation

Extend `ast/statements/tests/loop_parsing_tests.rs:1748–1782`, `render/tests/source_snapshot_tests.rs` and `tests/cases/loop_invalid_bindings` as appropriate. Compare terminal and terse for all four reasons, asserting code, site, five fields and no slash example. Check that `f {: loop 0 to 10 |i, index| {} }` parses.

#### Linked findings

[AUD-0189-F02](../closed_audits/AUD-0189-structural-slot-composition-diagnostics.md#aud-0189-f02-terse-slot-loop-remedies-contain-invalid-slash-bindings) closed the template remedies for `MOTH-SYNTAX-0021` and `MOTH-SYNTAX-0022`. This is a separate message owner. F06 concerns selection of a different loop reason before rendering.

### AUD-0248-F02: Error return slots point into the function body

- State: `closed`
- Kind: `Diagnostics`

#### Evidence

Two ordinary declarations produce `MOTH-RULE-0062`.

- `f {-> Error!, I32: return 1 }` gives `invalid_function_signature.error_slot_not_last`, “The error return slot must be the final return slot in v1.” The primary is `return` at `[19,25)` (1:20). The misplaced type starts at `Error`, `[6,11)`.
- `f {-> Error!, Error!: }` gives `invalid_function_signature.multiple_error_return_slots`, “Function signatures can only declare one distinguished error return slot.” The primary is `}` at `[22,23)` (1:23). The second `Error` is at `[14,19)` and the first at `[6,11)`.

`headers/top_level_classifier.rs:172` and `headers/header_dispatch.rs:269–324` route the callable head to `declaration_syntax/signature_members.rs:588–624`. Each return slot saves its type start before consuming `!`. The list parser advances past `:` before `validate_return_slots_syntax` uses `current_source_span` for both failures (lines 1776–1796, 1819, 1869–1873, 1930–1994, 2004–2006 and `declaration_syntax/mod.rs:126–128,218–221`). `diagnostics/families/generics_traits_api.rs:850–864,1591–1600` stores the supplied primary through `invalid_function_signature` with no label roles. `diagnostics/reason_keys.rs:642–643` and `render/declarations.rs:272–305` preserve the distinction in prose.

#### Counter-explanation tested

Validating the completed list is sensible. The primary would also be defensible for a missing body token. Both lists already have their separator, and changing only the body changes the reported token. A retained slot site replacing the cursor site before display would disprove this. The constructor and report path use the supplied site unchanged.

#### Violated contract or cost

The signature contract permits one final error slot. Investigating the body cannot resolve either conflict, and a duplicate has no indication of the earlier slot.

#### Root owner

`validate_return_slots_syntax` already has the offending `ReturnSlotSyntax.value.span` values.

#### Suggested correction

Use the misplaced slot's retained type span, or the second error slot's span for a duplicate. Permit a typed label for the first error slot in the duplicate case. The nearby duplicate parameter path at `signature_members.rs:995–1006` illustrates earlier-site attribution.

#### Fix scope and preserved invariants

Keep list validation timing, duplicate precedence, the two reason keys, code and preparation failure lane. No second scan of the head or body.

#### Required validation

`ast/statements/tests/function_parsing_tests.rs:66,618–634` checks code and reason. Add exact site and earlier-label assertions for both cases with a shifted body, multiline head and trailing comma. Check legal `f {-> I32, Error!: return 1 }` and `f {-> Error!: }`. Preserve missing-colon precedence.

#### Linked findings

None found for this ordinary return-list validator.

### AUD-0248-F03: A late case in a binary if is offered as its own repair

- State: `closed`
- Kind: `Diagnostics`

#### Evidence

```moth
f {:
    if true {
        {}
        case false: {}
    }
}
```

The line-initial `case` at `[38,42)` (4:9) selects `MOTH-SYNTAX-0028`, `invalid_match_arm.expected_arm_header`. The message is “Expected a match arm like `case pattern: ...` or `else: ...`.” The source already supplies that `case` form.

`ast/statements/if_headers.rs:59–98` uses the first significant body token after the condition. Prefix skipping (`ast/cursor.rs:543` and `utilities/token_scan.rs:1494`) leaves the plain scope opener, so the decision is binary. `ast/statements/body_dispatch.rs:668–677,744–775` parses the scope and yields at `case`. `ast/statements/diagnostics.rs:41–60` exempts arm markers from the sibling check. `ast/statements/branching.rs:251–323,595–644,1476–1501,1572–1578` sends the non-`else` marker through `consume_decision_close` to `expected_arm`. The `invalid_match_arm` family and renderer faithfully describe a missing arm header (`diagnostics/families/choices_control_flow.rs:741–756`, `diagnostics/reason_keys.rs:1174`, `render/syntax.rs:663–692`).

#### Counter-explanation tested

The fallback would fit a parser still expecting the first match arm. The initial plain scope already selected a binary body. A legal switch to match mode after a statement would disprove this finding. The braced `if` classifier and binary grammar permit only a subsequent `else:` or the closing brace at this boundary.

#### Violated contract or cost

The reported position is useful but the explanation invites the developer to repeat the rejected spelling.

#### Root owner

The binary path into `consume_decision_close` knows the selected form. The generic `expected_arm` fallback loses it.

#### Suggested correction

For this binary boundary, retain a specific reason such as “A `case` arm cannot follow statements in a binary `if`. To match a subject, start the body with `case`.” Avoid prescribing a behaviour-changing move.

#### Fix scope and preserved invariants

Keep the site and stable family for this malformed arm. Preserve genuine missing-arm, missing-colon, `when` and mixed-mode explanations, without reclassifying the body.

#### Required validation

Extend `ast/statements/tests/branching_tests.rs:130–221,1016–1047` with the example, a valid binary body and a subject match starting with `case`. Assert the reason, primary and useful explanation. With a second independently malformed function, require one primary per failed body in deterministic header order under sufficient allowance.

#### Linked findings

AUD-0196 covered other braced-control boundaries. No earlier resolution found for a late `case` after a binary statement.

### AUD-0248-F04: A second decimal point is omitted from the reported number

- State: `closed`
- Kind: `Diagnostics`

#### Evidence

`value = 1.2.3` selects `MOTH-SYNTAX-0008`, `invalid_number_literal.multiple_decimal_points`. “Can't have more than one decimal point in numeric literal '1.2'.” The range `[8,11)` (1:9) covers `1.2` and stops before the second dot at `[11,12)`.

`tokenizer/numeric.rs:36–56` peeks at the second dot, interns the consumed prefix and immediately constructs `invalid_number_literal`. `tokenizer/stream.rs:201–211,237–264` advances the byte offset only on consumption. `diagnostics/families/token_lexical.rs:1286–1320` stores that text and reason. `diagnostics/reason_keys.rs:263` and `render/syntax.rs:104–118,175–189` give the resulting key and quotation. `tokenizer/tests/lexer_tests.rs:282–296,655–664` explicitly expects the text `1.2`.

#### Counter-explanation tested

Stopping before a possible following construct limits scanning. That would be sound if the message identified the quoted text as a prefix and pointed to the unexpected dot. Both the quotation and underline exclude the only evidence of the stated failure. A second dot in either reported range would contradict this trace.

#### Violated contract or cost

A valid decimal appears to violate its own spelling rule. The first unexpected character is already known.

#### Root owner

The early `MultipleDecimalPoints` branch in `tokenizer/numeric.rs` and that reason's description in `render/syntax.rs`.

#### Suggested correction

Keep the prefix fact, mark the extra dot with an exact byte span and describe it as “Unexpected second decimal point after `1.2`.” No need to consume the rest of the candidate number.

#### Fix scope and preserved invariants

Preserve `MOTH-SYNTAX-0008`, sign and separator spelling, other numeric reasons and token boundaries.

#### Required validation

Pair the lexer assertion with a rendered message and exact dot location for `1.2.3`, `1.2.` and `-1_000.2.3`. The proposed uppercase `1E2` positive control contradicted the canonical lowercase exponent rule. Check `1.2` and `1e2` remain valid, `1E2` remains rejected and `1e+` still selects missing exponent digits. The synthetic case in `render/tests/family_render_tests.rs:822–848` alone cannot establish what the scanner captured.

#### Linked findings

None found.

### AUD-0248-F05: A malformed dollar marker blames the valid equals sign

- State: `closed`
- Kind: `Diagnostics`

#### Evidence

`value $= "name"` selects `MOTH-SYNTAX-0007` without a reason key. The message is “Invalid character: '='” while the primary `[6,7)` (1:7) covers `$`. The equals sign is at `[7,8)`.

`tokenizer/lexer.rs:643–650,693–715,784–787,1330–1357` consumes `$` and, except for `$(`, enters `tokenize_style_directive`. When the next scalar cannot begin a name, it passes that unconsumed scalar together with the marker span to `invalid_character`. `diagnostics/families/token_lexical.rs:1269–1283` carries only the scalar, so `render/payload.rs:110–119` calls it invalid without any context. `tokenizer/tests/lexer_tests.rs:116–148,1921–1923` deliberately pairs `=` with the `$` span for the removed marker.

#### Counter-explanation tested

The next scalar is invalid as the start of a directive name. Naming it would be defensible if the message supplied that constraint. It does not. The ordinary assignment path at `tokenizer/lexer.rs:833–866` accepts `value = "name"`. Deleting the character named in the error leaves the invalid marker behind. A contextual explanation tying the two characters together would disprove the mismatch.

#### Violated contract or cost

The caret and text direct the reader to different edits. The family drops the specific expectation the lexer tested.

#### Root owner

`tokenize_style_directive` at the rejected first name character. The general unknown-character path already reports the consumed scalar.

#### Suggested correction

Retain the marker context in the typed lexical diagnosis. Explain that `$=` is not an assignment marker or that `$` must be followed by a directive name here. Anchor the marker or complete invalid pair consistently. Do not infer the intended binding's mutability.

#### Fix scope and preserved invariants

Keep the existing character family and ordinary unknown-scalar behaviour. Preserve the separate `$(` route, directive recognition, assignment spacing and lexical fail-fast behaviour.

#### Required validation

Extend the marker test with `$1`, a direct unknown scalar, `$(`, a known directive, a quoted `"$="` and ordinary `value = "name"`. Assert matching text and primary bytes in terminal and terse output, with one lexical failure for each rejected example.

#### Linked findings

None found for the malformed prefix. Earlier directive placement work starts after recognition.

### AUD-0248-F06: Closed loop bindings are reported as missing a pipe

- State: `closed`
- Kind: `Diagnostics`

#### Evidence

`f {: loop 0 to 3 |i| extra more {} }` gives `MOTH-SYNTAX-0029`, `invalid_loop_header.missing_closing_pipe`, “Missing closing pipe in loop bindings.” The primary is `more` at `[27,31)` (1:28). The two binding pipes are at `[17,18)` and `[19,20)`. The first trailing token is `extra` at `[21,26)`.

`utilities/token_scan.rs:783–878` and `ast/statements/loops.rs:423–475,538` bound the header at the brace. `ast/statements/loop_headers.rs:505–517,552–562,799–872,2376–2421` collects top-level pipe positions. When the final token is not a pipe, it checks for a misplaced `by` after a pair, then otherwise reports `MissingClosingPipe` at the last token. The `invalid_loop_header` constructor and key in F01 carry that selection to `render/syntax.rs:700–705,797–821`.

#### Counter-explanation tested

A binding suffix must end the header. A single unmatched opener warrants a missing closer and `|i| by 2` already gets targeted step advice. In the example the scan has both delimiters, one name and no `by`. A missing second top-level delimiter or a recognised continuation after the pair would change this diagnosis. Neither applies.

#### Violated contract or cost

Adding the allegedly missing pipe would create a third delimiter. The reported location also skips the first unexpected token.

#### Root owner

`parse_pipe_binding_suffix_cursor` decides too early from the last token despite retaining the pipe positions.

#### Suggested correction

For an established complete pair, distinguish unexpected trailing content at its first significant token. Explain that loop bindings must come last in the header. Keep the existing step explanation when `by` follows the pair.

#### Fix scope and preserved invariants

Use the existing bounded scan and loop family. Preserve genuine missing, extra or malformed pipes, empty bindings and distinct step failures. Avoid assuming a statement brace in a shared header diagnostic.

#### Required validation

Extend `ast/statements/tests/loop_parsing_tests.rs:2096–2101` with one and two trailing names, a collection counterpart, `|i`, `|i| by 2`, an empty pair, an extra pipe and a valid `|i| {}` suffix. Check code, reason, first offending span and message.

#### Linked findings

F01 concerns valid advice damaged by presentation. This reason is already wrong in the draft.

### AUD-0248-F07: Malformed character literals hide the offending scalar

- State: `closed`
- Kind: `Diagnostics`

#### Evidence

`letter = 'ab'` gives `MOTH-SYNTAX-0009`, title “Invalid character literal”, with no reason key or message. The primary `[9,11)` (1:10) covers `'a` and omits `b` at `[11,12)`. For `letter = '🦋b'` the primary is `[9,14)` and `b` starts at byte 14. An empty `''` and an unclosed `'a` at EOF reach the same title.

`tokenizer/lexer.rs:801–813` consumes one scalar and only peeks for the required closing quote. Every failed check calls `invalid_char_literal` with the consumed span. `diagnostics/families/token_lexical.rs:1322–1336` has no facts. `render/payload.rs:193–203,1056–1065` leaves the title as the terse text. The Moth assertion in repository file `src/compiler_tests/mon_syntax_parity/strings.rs:145–162` explicitly pins `'a`.

#### Counter-explanation tested

A prefix can be useful for an unterminated literal. Here the lexer can see an unexpected scalar where the closing quote belongs. A reason distinguishing it, or an underline reaching that scalar, would rebut the respective omissions. The title-only family cannot make the distinction. The progress matrix mentions cleanup, and the accepted single-scalar rule already applies.

#### Violated contract or cost

The developer has to guess whether to supply a character, close the literal or shorten it. The primary omits the very character that triggered rejection.

#### Root owner

The single-quote branch in `tokenizer/lexer.rs` discards the failed delimiter check before creating the draft.

#### Suggested correction

Distinguish an empty literal, EOF without a closer and an unexpected scalar after one character. Explain the one-scalar rule, identify the missing quote at EOF or highlight the unexpected scalar precisely. Mention double quotes only if the author intended text.

#### Fix scope and preserved invariants

Keep `MOTH-SYNTAX-0009`, Unicode scalar semantics and exact UTF-8 bytes. No new escape syntax, scanning for a distant quote or change to MON.

#### Required validation

Check the three failure shapes, multibyte `'🦋b'` and valid `'🦋'` in the lexer. Assert a single primary, exact bytes, reason and displayed constraint. A separately accepted fix should reconcile the Moth source expectation above while preserving the independent codec expectation.

#### Linked findings

No specific tracked case found beyond the general status note in `docs/docs/progress/@entry.moth:54–68`.

## Checked and clean

- **Lexical boundaries.** `tokenizer/text_modes.rs:82–164` records the start of a backslash and consumes the entire unsupported scalar, including multibyte text. A trailing backslash and an attempted physical LF or CRLF continuation keep the single backslash site. They have distinct `MOTH-SYNTAX-0034` reasons. A missing quote at ordinary EOF selects `MOTH-SYNTAX-0006`. Compare `tokenizer/tests/lexer_tests.rs:437–517,625–664`.
- **Preparation.** `tokenizer/lexer.rs:574–589` propagates lexical failure. `headers/types.rs:1990–2006` and `headers/parse_file_headers.rs:213–226` keep the source draft separate from operational failures and validate its sites. Balanced capture in `headers/header_dispatch.rs:622–682` is a prerequisite for body recovery. Continuing into another statement on an untrustworthy token stream would exceed that boundary.
- **Declarations.** `declaration_syntax/declaration_shell.rs:129–199` distinguishes an absent initialiser from an empty right-hand side and retains the assignment site as a fallback. Local bindings enter that shell at `ast/statements/declarations.rs:280–294`. See `render/declarations.rs:384,440–458`. `declaration_syntax/signature_members.rs:654–669,1389–1404` separates a missing comma with a projected found token from an absent default at a member boundary.
- **Body recovery.** `ast/statements/match_arm_boundaries.rs:35–91` stops a missing-colon search before a sibling arm. `ast/mod.rs:764` and `ast/statements/body_dispatch.rs:449–482` propagate the failing parse. In `ast/module_ast/emission/emitter.rs:276–337,695–726,768–793,881–885,1478–1510,2097–2108,2141–2149` the single-primary path retains the failed body's draft, admits later independent ordinary bodies in sorted header order and exits before finalisation. The module allowance counts primary errors. The 4,096-token recovery guard admits an exact fit and records skipped work separately (`module_compilation/options.rs:36,114–133`). `ast/tests/parser_error_recovery_tests.rs:647–689,770–794,824–847,970–994` specifies the malformed arm plus a separate function error, exact fit, overflow and a one-error allowance. The two recovery fixtures listed above provide integration expectations.
- **Presentation.** For these local sites, `diagnostics/{draft,prepared,freeze,compaction,view}.rs` retains source ownership. `render/subject.rs:46–65,113–120` and `render/context.rs:173–240` resolve the recorded primary. Terminal and dev-server use the shared payload, with HTML escaping at `render/dev_server.rs:198–212`. The terse example in F01 changes during field sanitisation. The other bad sites or missing facts originate upstream.

## Limitations

The original inspection was static. It excludes generics, traits, map migration, templates, MON behaviour, full directive semantics, expression and pattern semantics, other declaration kinds, backend or target-specific validation, multi-file remapping, warning publication, scheduling and recovery of batches outside the sampled ordinary-body path. These have distinct owners or fall outside the requested syntax boundary.
