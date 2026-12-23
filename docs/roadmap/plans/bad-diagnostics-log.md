# Quick note of noticed bad diagnostics to fix

## HTML warnings in long `$html` bodies point at the template opener

```moth
sidebar #= [$html:
    <p>(more than about 1 KB of markup)</p>
    <script>
        console.log("hello")
    </script>
]
```

Short bodies now underline the exact `<script` tag, but a body longer than about 1 KB still labels `[$html:` on the declaration line. The body token's span is stored in the extended span table, and `SourceSpan::narrow_inline` cannot read its start offset without the source's `ExtendedSpanBuilder`, which formatter execution can't reach. Fix it by threading span-builder access into `TemplateFormatter::format` or by recording a report-time offset fact that narrows the span when the diagnostic is frozen.

## Mutable alias conflicts don't label the later alias use

```moth
data ~= 42
first ~= data
~data = 8
io.line([:after first=[first]])
```

This is now rejected with MOTH-BORROW-0007 "Cannot mutably access `data` because `first` may alias the same value." The diagnostic labels the alias creation on line 2 but not the use of `first` on line 4 that keeps the alias live. `INVALID_MUTABLE_ACCESS` supports one related site, so it needs a second label slot for the live use.

## A text loop or guard supplying an optional default slot is described as raw text in a collection

```moth
note #String = [:<[from, String?]>]
[note, loop 0 to 2 |i|:hi]
outer #String = [:([note:a[if from:x]b])]
```

Both lines report MOTH-SYNTAX-0022 "Raw text cannot supply elements of an ordered construction". The same loop around `["hi"]` reports MOTH-RULE-0052 and explains that a branch or loop can't decide whether the slot is supplied. The text forms should give that message too.

The text forms also point at the wrapper's name instead of at the loop or guard.

## A value slot's declaration is labelled as a previous declaration

```moth
n #[I32] = [:[from number I32]]
x #= [n:]
```

The missing value error labels the slot with "previous declaration here" although nothing was declared twice. Call and multi-bind errors use the same label for a target's declaration. These sites need a label which says the slot, parameter or binding was declared there.

## A stored insert's type error names one of its two sites

```moth
single #[I32] = [:[from number I32]]
bad #= [in number, "x"]
o #= [single, bad]
```

The error points at `"x"` and doesn't name the application which failed. When `bad` is imported it points at the application and doesn't name `"x"`. Both sites should be labelled.

## A stray comma after a slot predicate asks for a body that is already there

```moth
wrapper #String = [:[if from title String? is none,:t]]
```

This reports MOTH-SYNTAX-0021 "`if from` requires a `:` body" although the colon follows the comma. It should point at the comma and say to remove it.

## A comment in template text widens a formatter diagnostic

```moth
page #String = [$md:
First line. [-- check this]

Link: @#Bad_1!
]
```

The invalid marker is reported at the start of the text run instead of on the line that holds it. Removing the comment restores the exact position. The text on both sides of the comment is one token whose span also covers the comment, so `SourceSpan::narrow_inline` can't map an offset back to the source and the callers in `styles/validation.rs`, `styles/whitespace.rs` and `styles/markdown/types.rs` use the whole run. Ending the token at the comment isn't a fix on its own: whitespace trimming, the empty body check, the space before a named insert and collection text slots each read one text piece at a time, so output changed. The run needs its own offsets for the removed parts.
