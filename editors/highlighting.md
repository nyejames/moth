# Highlighting vocabulary

This is the V1 coverage contract, not a claim that the initial grammar implements every row. Use ordinary Tree-sitter capture conventions and adapt to each host's native faces or token types. The compiler's lexical inventory and canonical language reference own spelling, syntax and reservation rules. Read them again at activation. Syntactic role is not resolved symbol identity.

## Code and data

- `@comment`: `--` line comments in code, template heads and MON, not in template body text. `@comment.documentation` for the `--` that opens a documentation template. The template after it keeps its ordinary roles.
- `@keyword`, `@keyword.conditional`, `@keyword.repeat`, `@keyword.return`, `@keyword.exception`, `@keyword.import`, `@keyword.type`: branching, match/readiness arms, loops, returns, catches, casts, aliases, execution constraints and dependency clauses. Context matters. Include `case`, `when`, `through` and `into` at cutover. Template slot reads, guards and inserts use the reserved `from` and `in` as `@keyword`. The `if` of a guard is conditional and the `from` of a slot loop is a repeat keyword. Leave `select` available. When reusable generics land, release `type` and keep `ANY` ordinary in both Moth and MON. Retired bare words do not get keyword colour.
- `@keyword.directive`: source `$export`, `$config`, `$runtime`, `$region`, `$test`, `$fast_math`, plus accepted future directives only when their contract exists. Template directives `$raw`, `$escape_html`, `$md`, `$html`, `$css`, `$code`. The retired `$doc`, `$todo`, `$note`, `$slot`, `$in`, `$supplied`, `$before`, `$after` and `$fresh` have no production and stay unknown directives. Unknown directives remain identifiable without a fabricated validity verdict.
- `@operator`: assignment and compound writes, mutable and compile-time markers, arithmetic, comparisons, word operators, range, error/option propagation, return arrows, channel send/receive, qualification and `..` spread in a construction head. Neither `=>` nor `&` is an accepted operator. Distinguish postfix type markers and Never return contract structurally.
- `@punctuation.bracket`, `@punctuation.delimiter`, `@punctuation.special`: round, square, brace and pipe delimiters, commas, head/body colon, arm colon, projection dot and qualification delimiters. No semicolon scope marker or fat-arrow match arm in the new syntax.
- `@string`, `@string.escape`, `@character`, `@number`, `@number.float`, `@boolean`, `@constant.builtin`: quoted text and characters, exact-width-independent numeric spelling, booleans, `none`. Distinguish source and MON escape rules. Do not infer literal numeric widths.
- `@type`, `@type.definition`, `@type.builtin`, `@type.parameter`: nominal Custom Types, aliases, type references, generic parameters/arguments, fixed-width numeric types, `Dec` and canonical `Dec0` through `Dec256`, `Bool`, `Char`, `Byte`, `None`, `True`, `False`, `Error`, `This` where appropriate. Capture the exact Moth type reference `String` as `@type.builtin`. In its expanded spelling `[Char]` only `Char` receives that role. Keep `string`, `_string` and MON names in their ordinary roles. Distinguish collection/map/optional type syntax from value construction. Removed Int/Uint/Float/Number and Wire/Route are not builtin aliases.
- `@type.trait`: nonempty trait declarations and known trait references. Map to interface/type where the host has no trait capture. Keep `Item = {}` distinct. Leave ambiguous limit names and direct inputs to semantic resolution. Remove claim and incompatibility captures at the structural cutover.
- `@constructor`: Custom Type constructor occurrences where syntax distinguishes them, including qualified/contextual variants. `@constant.enum` for variant definitions and explicit variant patterns/references. MON qualifiers follow literal-only syntax.
- `@function`, `@function.call`, `@function.method`, `@function.method.call`, `@function.builtin`: declarations, method/requirement signatures, call and receiver-call shapes, compiler intrinsics such as assert. Calls whose role requires resolution stay a neutral call role until semantic tooling exists.
- `@variable` marks bindings and neutral reads in value positions, such as template heads, directive operands and defaults, call arguments, binding values and return expressions. `@variable.parameter`, `@variable.builtin`, `@variable.member` and `@property` distinguish parameters, captures, `this`, projections and labels for fields, arguments and records. MON fields are data, never local declarations.
- `@constant`: explicit compile-time binding definitions and syntactically known constants. Do not assume every capitalised name is a constant or every reference has resolved mutability.
- `@module`, `@module.builtin`, `@string.special.path`, `@label`: dependency providers, aliases, qualified reads, file and resource values, reserved root paths, exported route suffixes, builder destinations and named regions. Distinguish paths from Markdown links, annotations and section IDs.
- `@error` or host equivalent: local malformed syntax and recovery ranges only, including a `--[...]` template where code can't hold documentation. No type, lifetime, target or schema diagnostics from a CST.

The [Char-arm fixture](tests/fixtures/character-arms.moth) checks that an
escaped backslash immediately before a closing quote doesn't consume the arm
colon or later literals. The shared grammar already recognises the approved
Moth Char escapes. Use the fixture to compare native ranges and VS Code's
Wasm and TextMate paths, and inspect the projected Zed grammar in the host.
A passing stock Zed smoke doesn't establish highlight parity.

## Templates and documentation

Plain body text uses `@string` or the host's neutral text scope. Moth owns construction delimiters, nested code, directive names, wrapper/head expressions, slots, insert/guard targets and positional keys. A comment in a head is one opaque range up to its line break or the head's closer. Raw and escaped text have plain presentation while preserving nested Moth contributions. A `--[...]` documentation body defaults to the same presentation as `$md`, with explicit formatter overrides. This is presentation only: the compiler does not implicitly apply Markdown formatting to documentation.

Moth Markdown uses markup headings, strong/emphasis, lists, inline code, link target/label and explicit section-ID captures (e.g. `@markup.heading`, `@markup.strong`, `@markup.italic`, `@markup.list`, `@markup.raw`, `@markup.link.url`, `@markup.link.label`). Use actual Moth Markdown, not CommonMark fences, pipe tables or ordinary Markdown links. Only the outer `.mtf` body defaults to Markdown. Authored templates use the same highlighting as in `.moth`: `if from` guards, slot loops, `in` inserts and other bodies select Markdown only with their own `$md`, even inside a Markdown parent. Moth expressions keep their own highlighting.

`$html` and `$css` (including `"inline"`) require their guest grammar captures. Include HTML tags, attributes, entities, comments, text, CSS selectors, declarations, properties, values, units, strings and comments through native guest parsers. Avoid claiming compile-time CSS validity. Moth interpolation must remain visible.

## Code-listing inventory

The compiler's `LANGUAGE_ALIASES` in `src/compiler_frontend/ast/templates/styles/language_profiles.rs` is the current authority. At the branch inspection the supported aliases were:

- Moth: moth
- JavaScript: js, javascript
- TypeScript: ts, typescript
- Python: py, python
- Rust: rs, rust
- Shell: bash, sh, shell
- HTML: html
- Markdown: md, markdown (code listing guest, distinct from Moth Markdown)
- TOML: toml
- JSON: json
- YAML: yaml, yml
- CSS: css
- C: c
- SQL: sql
- Plain text: txt, text
- No operand: generic code highlighting

A computed operand gets a conservative fallback without evaluation. Unknown or unavailable parsers must not cause incorrect Moth code ranges. Listing brackets are literal balanced source, not live outer template children. Use one guest parser per selected language and appropriate host capture mappings. Avoid treating aliases as new languages. Verify the literal alias inventory and guest availability at activation.

## Acceptance

Every role must have a real source-range witness in its owning corpus or host test. Separate syntax-only coverage from semantic refinements. A function call versus constructor distinction that needs resolution remains neutral until LSP. Distinguish grammar coverage, shared query coverage and actual editor rendering. No requirement for identical colours across themes.

## Pre-activation coverage

**Verified** means a portable range test or a pinned host checked an authored occurrence. It does not cover every spelling, semantic distinction or host. **Syntax only** means a grammar or query exists without that range proof, or the role awaits the delivered language. **Blocked** refers to a named host boundary, not a missing shared role.

| Role family | Verified | Syntax only or deferred |
|---|---|---|
| Comments and directives | `@comment` for line and head comments, `@comment.documentation` for the documentation marker and `@keyword.directive` including `$escape_html` | — |
| Keywords and operators | `@keyword`, `@keyword.conditional`, `@keyword.repeat`, `@keyword.return`, `@keyword.exception`, `@keyword.import`, `@keyword.type` and `@operator` for authored writes, comparisons, qualification and tested symbolic and word operators | Verify braced closures, channel `<<` and `>>` and `when` arms against delivered source cases at activation. |
| Delimiters and literals | `@punctuation.bracket`, `@punctuation.delimiter`, `@punctuation.special` for `case` and `else` arm colons, `@string`, `@string.escape`, `@character`, `@number`, `@number.float`, `@boolean` and `@constant.builtin` for `none` | — |
| Types, constructors and calls | `@type`, `@type.definition`, `@type.builtin`, `@type.parameter`, `@type.trait`, MON `@constructor`, `@constant.enum` in MON and explicit source `case` arms, native `@function` colour, `@function.call`, `@function.method` for signatures and requirements, `@function.method.call`, `@function.builtin` | Bare `is name` in a value-producing condition stays neutral. Constructor and variant meaning in source, resolved method identity and trait/receiver validity stay compiler-owned. |
| Names, paths and recovery | `@variable` for bindings and neutral reads in template heads, directive operands and defaults, expressions, call arguments, qualified selections, record and map entries, control expressions and source value slots. Specific name roles cover parameters, builtins, members, properties, constants, modules and labels. Local `@error` marks recovery. | Malformed HTML recovery inside an interpolation can give a recovered tag name the neutral variable capture. No capture resolves names, schema, builder slots, mutability, region execution or semantic errors. |
| Templates and Markdown | Plain/raw text and generic listing boundaries, Moth Markdown heading/list/strong/emphasis/code/link/ID ranges, Standard Markdown block and inline ranges, and all 24 literal listing aliases (22 parsed and two plain) | CommonMark syntax stays outside Moth Markdown. Standard Markdown listings do not run recursive fenced-language injections. |
| HTML and CSS | Guest tag, attribute, entity, selector, declaration/property and value ranges, including inline CSS and authored holes. Runtime evidence covers comments, quoted text and units. | Checked syntax and colour do not establish compiler formatter validity. |

**Host limits:** Stock Zed paints the full HTML attribute capture across an excluded interpolation. Stock Code's TextMate keeps a guest scope past `]` for the constructs named in the [VS Code README](vscode/README.md). The lead accepted both as non-blocking host limitations. They still need a recheck on the release target. See the [handoff](pre-activation-progress.md) for exact witnesses, actual editor proof and the narrower coverage of individual hosts.
