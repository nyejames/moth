# Moth Formatter Design

Moth keeps one canonical spelling for each construct. The formatter converts
a small set of keyboard-accessibility alternatives to canonical punctuation
and lays out code so you can follow nested scopes.

This document owns formatting policy and the input mapping. The
[language reference](developer-docs/language/overview.mtf) defines valid source,
the [compiler design](compiler-design-overview.md) covers diagnostics and the
[build-system design](build-system-design.md) covers command orchestration.

## Goals and boundaries

The official formatter should:

- Produce consistent, canonical Moth source independent of keyboard layout or editor.
- Preserve the meaning of valid code and leave authored literal content intact.
- Produce identical output when run repeatedly on already formatted source.
- Reuse the compiler's authoritative syntax and tokenisation infrastructure.
- Work as built-in tooling without requiring an editor extension, keyboard remapping or third-party formatter.
- Allow explicit formatting and future opt-in automatic invocation without slowing ordinary compilation.

Source formatting and template output formatting have different responsibilities. The source formatter edits authored `.moth` and `.mtf` files. Compiler directives such as `$md`, `$raw` and `$code` format or interpret *template output*. They do not control source-code layout or keyboard normalisation.

The formatter does not add compiler syntax, change runtime semantics or require every project to adopt one editor workflow. It follows the language's settled layout conventions. Remaining choices such as line wrapping and comment layout stay separate design work.

## Keyboard-accessibility input alternatives

### Canonical source rule

Moth accepts only its canonical punctuation in compilable source. Keyboard alternatives are reserved **formatter inputs**, not operators, token aliases or additional valid source spellings.

The formatter recognises an alternative in a syntactic position, replaces it with the designated canonical character and writes canonical source. Normal compilation never performs this conversion, including when building or checking a project that has not opted into formatting.

The formatter recognises three alternatives.

- `§` (section sign, U+00A7) becomes `~` for mutability and exclusive access. It helps layouts where the section sign is easier to reach than tilde.
- `¡` (inverted exclamation mark, U+00A1) becomes `~`. It provides an accessible choice on Spanish layouts where neither tilde nor section sign is convenient.
- `°` (degree sign, U+00B0) becomes `^` for exponentiation. It helps layouts where caret is a dead key, notably German keyboards.

All three alternatives are reserved for tooling. The mapping is the same on every operating system and keyboard layout.

For example, the formatter converts these invalid input spellings:

```moth
count §= 0
¡count += 1
power = 2 ° 8
```

Into the only valid source spellings:

```moth
count ~= 0
~count += 1
power = 2 ^ 8
```

### Syntactic and literal contexts

Reservation applies to syntactic positions, not to every occurrence of a character in a source file. The formatter must preserve ordinary content in:

- Quoted strings and character literals.
- Source comments.
- Literal template bodies, including nested and implicitly authored `.mtf` template content.

Template heads, interpolated expressions and other code-bearing regions still follow the canonical source rule. Their boundaries must come from the same lexical rules the compiler uses. A blind whole-file character replacement would corrupt documentation, text and code examples embedded in templates.

For example, formatting `count §= 0` in code must not change `"See §4"` or the text `See §4` inside a template body.

### Compiler diagnostics

The normal compiler rejects reserved alternatives when they appear where syntax is expected. The existing lexical or syntax error path should issue a specific diagnostic that:

- Identifies the encountered alternative and its canonical replacement.
- Explains that the character is reserved for formatter input, not valid Moth syntax.
- Suggests running the official formatter to convert it.
- Points to the authored character with the usual source location information.

These diagnostics belong to ordinary compiler error handling. They do not authorise compilation of the alternative character and must not require a separate source scan or normalisation pass during ordinary compilation.

### Formatting incomplete source

Keyboard normalisation should remain useful while a file contains unrelated syntax errors. The formatter should be able to convert safely identifiable alternatives without first requiring a fully valid program.

Recovery must respect strings, comments and template boundaries. When malformed source makes the boundary uncertain, the formatter should leave the ambiguous region unchanged and explain why, rather than risk altering literal content. The exact recovery strategy and how it interacts with general formatting remain open design work.

## Formatter behaviour

### Source stability

For valid Moth source, formatting preserves program semantics. The formatter must respect syntax-sensitive operator spacing, block delimiters, comments and template content. It must not treat template text as ordinary code or change authored string content while improving code layout.

Formatting must be deterministic and idempotent. After one successful run, another run with the same settings produces no further changes. Input alternatives always produce the same canonical result as typing the canonical character directly.

Braces enclose executable scopes or signatures. Canonical formatting puts a named function's signature on a new line after the opening brace, with a separate implementation colon aligned with the declaration. When the head is empty, with no parameters and no return contract, keep the colon beside the opening brace as `name {:`. The grammar also accepts a nonempty head and colon on the opening line. Short callback signatures may remain inline. Callable, callback and trait heads treat internal newlines as whitespace and use commas between members. A signature-only form has no implementation colon.

Trait declarations keep `=` before the outer brace. Format common fields and head-only method requirements one per line in a mixed list. Keep an unrestricted generic compact as `Item = {}` when it contains no comments. Preserve comments in comment-only requirements. Use ordinary assignment spacing in `Number = NUMERIC` and `Textual = DISPLAY_TEXT`. Formatting need not resolve a bare name on the right of `=` to distinguish a limit from a value. It preserves direct trait inputs and named generic uses, without deciding which slots should share a parameter.

Keep `of` and the written argument order in both declarations such as
`Box of Item = (value Item)` and receiving types such as `Box of I32`.
The formatter neither infers an applied type from constructor arguments nor
adds or removes an annotation.

Control headers precede their body braces and use ordinary logical-line continuation. The opening brace stays on the control header's logical line. Plain scopes contain statements directly, including an empty `{}`. A binary conditional keeps line-initial `else:` inside the same brace pair, aligned with `if`. Arm headers in matches and subjectless conditionals start logical lines, canonically indented one level, with their statements another level. The first `case` or `when` starts the next logical line after the opening brace. Apply the same layout to ordered predicates and readiness offers.

`$region name` follows ordinary source-directive attachment, with its target beginning on a later line. A plain-scope target therefore starts with `{` on its own line. The formatter preserves that attachment and does not move the directive onto its target's line. Keep `..` next to its head operand. Preserve nested child boundaries, slot routing and structural colons such as `[card:]`. Never insert a spread or change an ordinary head item into a body child. Preserve literal braces and semicolons in strings, raw bodies and embedded languages.

These requirements constrain future style decisions without choosing a line width, indentation width, blank-line policy or comment-reflow policy now.

Keep the leading underscore on a private field, including its uses in
constructor labels and capture selectors. Preserve capture aliases.
Place a facade's method selections on the line after bare `$export`.
Keep `Type.method` together. Continue a list after a comma and indent
subsequent lines by one level. Never add a trailing comma to that list.

### Map layout

Use one space on each side of `->` in a map type or entry. Keep an empty
map compact as `[->]`. A named argument, field or slot default still uses
`=`. Keep short maps inline. For nested maps, put each outer entry on its
own line and align the closing bracket with the opening line.

```moth
results [String -> [String -> I32]] = [
    "Lions" -> ["Priya" -> 10, "Rob" -> 12],
    "Bears" -> ["Emmy" -> 8],
]
```

Map layout does not change callable signatures or literal text. Formatting
never converts an assignment into an arrow.

### Template layout

Keep one or two short contributions inline. When a construction has three
or more attribute contributions or substantial nesting, put contributions
on separate lines. Indent child bodies one level and align a multiline
closing bracket with its opening line. Keep a short slot in the markup
that quotes it. Keep the structural control suffix in its head.

Keep a short Boolean predicate on one line. For a substantial guard body,
use an indented body on the next line and separate neighbouring multiline
guards where the markup permits whitespace. The examples use trusted
literal values, not a general-purpose escaping implementation.

```moth
clip #String = [$html:
    <video
        [if from controls is true: controls]
        [if from muted is true: muted]
        [if from playsinline is true: playsinline]
    >[from]</video>
]

panel #String = [$html:
    <div
        [if from id String? is |identifier|:
            id="[identifier]"
        ]

        [if from class:
            class="[from class]"
        ]

        [if from style:
            style="[from style]"
        ]

        [from attributes]
    >[from]</div>
]
```

The newlines fall inside the start tag. Moving the content slot to its
own line would add text around the content. Breaking the line inside
`class="..."` would change the attribute value.

For literal slot content, keep the colon tight when leading space is not
intended. For example, `[in class:signup]` contributes `signup`, while
`[in class: compact]` contributes a leading space that can separate class
tokens. Preserve `[in title:]` (empty text) and `[in title: ]` (one space)
as different values. Keep `[card:]` tight when applying without arguments.
Use a whole-value insert such as `[in width, 640]` for a numeric slot.

When a value needs several parts, a local name can make the insert easier
to read. Keep each spread with its operand in the construction that
builds the string. Pass the completed value to the slot.

```moth
modifier #= "compact"
classes #String = [.."signup", ' ', ..modifier]

signup_panel #= [panel:
    [in id:updates]
    [in class, classes]
    [in style, $css "inline":display: flex;]
]
```

These conventions guide authors and examples. The formatter preserves
the exact result, including literal whitespace in attributes, inline
prose and implicit `.mtf` bodies. Never move a whole argument into a
body, change a slot's declaration type or extract a binding to simplify
an expression. Browser-equivalent output is not necessarily identical
Moth text.

### Nested callable layout

Expand a callback signature that contains another callback parameter so each callable's inputs and results can be read separately. A short leaf signature may stay inline. In an expanded head, put each parameter on its own line and the owning return arrow on a separate line at the same indentation. Indent each nested head one level and align its closing brace with the parameter that introduces it. Keep any retention annotation after that signature's closing brace.

```moth
with_reader {
    action {
        read {-> String},
        -> String
    },
    -> String
:
    return action({:
        return "ready"
    })
}

message = with_reader({read:
    return read()
})
```

The three arrows belong to `read`, `action` and `with_reader` respectively. Only the named function and closure bodies have implementation colons. Commas remain explicit when wrapping, since head newlines do not separate members. Apply the same layout to callback parameters, callback fields and trait requirements. Preserve the existing indentation difference between binary branches and match arms.

### Callback API readability

Prefer callbacks that supply one clear operation. Repeatedly passing callbacks into other callbacks is a reason to review the API: explicit stages or a named domain type may make state, results and lifetimes easier to follow. Finite nesting remains useful when it expresses a real call-bounded capability, so nesting depth alone is not a reason for a warning or a new wrapper abstraction.

Move substantial callback work into an ordinary named helper when that clarifies its responsibility. Keep a small contextual closure that calls the helper with explicit arguments where needed. The [closure contract](docs/closures/closures.mtf) still requires an immediate receiving signature. This guidance adds neither standalone closure bindings nor named functions as callback values.

The formatter changes layout, not API structure. It never extracts helpers, invents types or rewrites nested callbacks into another abstraction. Those choices belong to the author.

### Compiler infrastructure reuse

The formatter should share the compiler's lexical definitions and source-context recognition, particularly the distinction between code, quoted content and template bodies. It should avoid a separate Moth grammar, a competing source scanner or independent interpretation of template structure.

The formatter must also tolerate the deliberately invalid alternative characters and incomplete edits. Whether this uses a tolerant tokenisation mode, retained source tokens or another compiler-owned interface remains an implementation design question. The chosen interface must preserve source locations and UTF-8 correctness when replacements change byte lengths.

### Toolchain integration

The intended user-facing entry point is `moth fmt`. Running it explicitly performs ordinary source formatting and keyboard normalisation together. Keyboard normalisation is part of the standard formatter contract rather than a separate required flag.

Ordinary `moth check`, `moth build` and development compilation leave source files untouched and do not invoke formatting by default. Later tooling may offer explicit opt-in formatting on save or before compilation, reusing the same official formatter. Where a build requests pre-compilation formatting, it should compile the resulting canonical source, rather than privately accepting noncanonical source in memory.

The precise command flags, configuration scope, editor integration and write/check modes remain open. Automatic invocation must never impose scanning or rewriting work on the default compilation path.

## Deferred design decisions

The following questions stay open for later formatter design work:

- **Source style:** indentation width, wrapping, comment placement and layout preservation beyond the settled head/body, arm and template conventions.
- **Partial or malformed input:** the recovery contract for ordinary formatting and safe keyboard normalisation in incomplete files.
- **Tooling surface:** path selection, check-only operation, configuration, formatter-on-save integration and opt-in pre-build execution.
- **`|` accessibility:** European layouts can make pipes cumbersome in contextual loop, pattern and catch captures. Evaluate whether a reserved input alternative would materially help new programmers.
- **Backslash (`\`):** a potential compact-keyboard alternative for `|` or `~`, with `|` worth considering first. Backslash already has a defined role in quoted-string escapes and literal template text. **It is not reserved as an alternative.** Reopen only after checking keyboard coverage and lexical safety.
- **Other punctuation:** revisit further alternatives only when keyboard evidence and usage frequency justify the extra reservation. The three mappings are fixed.

Supporting 40% and smaller keyboards through additional syntax alternatives is outside this design's goals. Those keyboards typically require layers for many common programming characters, making a language-specific replacement catalogue an unsuitable solution.
