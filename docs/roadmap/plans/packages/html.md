# Core HTML and CSS v1

**Status:** Accepted design, implementation blocked and paused. The package
programme controls activation. Complete the HTML template prerequisite gate
before starting this package slice. This plan does not claim new exports or
compiler support.

## Scope and package layout

Both `@core/html` and `@core/css` remain MothSource packages. Provide ordinary
HTML building blocks, a few composition shortcuts and inline CSS declarations.
Leave document metadata to the builder, list shorthand to Markdown, runtime
DOM and canvas behaviour to Builder packages and server actions to the server.
Leave rare and obsolete elements, SVG and MathML to authored HTML.

Keep each `@package.moth` readable. Use `--[:...]` documentation comments and
ordinary `--` section headings. Re-export constants directly from private
files such as `forms.moth` and `tables.moth` only where useful. No new compiler
special cases, generic attribute registry, reusable slot declaration syntax,
framework or compatibility aliases.

Check both sets of exported names together against the
[fixed template prelude](../../../docs/moth-templates/template-scope.mtf).
Regular `.moth` files import Core package members explicitly. The same facade
constants enter the flat `.mtf` prelude. Follow the
[template layout conventions](../../../moth-formatter.md#template-layout) and
[slot reference](../../../docs/templates/template-slots.mtf).

## HTML

### Facade inventory

```text
main header footer nav section article aside address search div span
h1 h2 h3 h4 h5 h6 p hr br
bold italic underline strikethrough strong em small mark sub sup abbr time
blockquote q cite del ins code pre codeblock kbd
ul ol li dl dt dd
a img picture source figure figcaption audio video track iframe canvas
details summary dialog
form label input checkbox radio select option optgroup textarea button
fieldset legend datalist output progress meter
table caption colgroup col thead tbody tfoot tr th td table_rows headers cells
checked disabled required readonly multiple selected open novalidate
controls muted autoplay media_loop playsinline default_track submit
```

Keep `bold`, `italic`, `underline` and `strikethrough` for `b`, `i`, `u`
and `s`. Keep `strong` and `em` distinct. Retire the nonstandard `large`
element and replace its consumers with an appropriate element and
`text.larger`.

### Slot conventions

Each element declares its own slots. Declare the common attributes in a
consistent order: `id`, `class`, element-specific attributes, `style` and
`attributes`. Required positional values also have explicit types.

| Key or role | Receiving contract | Output |
| --- | --- | --- |
| `id` | `String?` | One optional quoted attribute |
| `class` | Collecting text | One quoted class attribute if supplied |
| `style` | Collecting text | One quoted style attribute if supplied |
| `attributes` | Collecting trusted raw markup | Authored attribute fragments, including their own separators |
| Child markup | Collecting text through `[from]` | Authored markup in order |
| Required scalar | Explicit value type | Exactly one supply, unless a default is declared |
| Optional scalar | `T?` | Omit the complete attribute for `none` |
| Boolean attribute | `Bool?` inferred by `is true` | Bare HTML attribute only when true |

Use `[if from ... String? is |value|: ...]` for optional quoted text.
Use a value predicate for a Boolean attribute, not a routing presence guard.
An omitted or explicitly absent Boolean and `false` all omit the attribute.
An explicitly empty string produces an empty attribute, not absence.
Duplicate scalar supplies and unsupported attribute keys receive ordinary
slot diagnostics. Do not concatenate scalar values or silently pick a winner.

Collect classes, styles and raw attributes in source order without implicit
separators. For example:

```moth
card_class #= [in class:card]
featured_class #= [in class: featured]

[article, card_class, featured_class:
    [h2:Featured article]
]
```

The class value is `card featured`. A class or style insert supplied with
empty content emits an empty quoted attribute. Raw attributes are an escape
hatch for trusted authored markup, not a second typed attribute mechanism.
They may conflict with other attributes if misused.

Encode complete plain-text attributes and plain-text bodies once at the
receiving element with the strengthened `$escape_html`. Encode the complete
class and CSS declaration strings for their HTML attribute context as well.
This protects quotes and ampersands in CSS without changing its decoded value.
Do not escape ordinary child markup or raw `attributes`. HTML encoding does
not validate URL schemes, sanitise CSS or make arbitrary markup trusted.
Keep structural resource and route references intact until placement.

Use the same authored template syntax in `.moth` and `.mtf`. A plain
alternative, label, textarea or quoted value needs neither `$raw` nor
`$md`. A whole `String` remains a value, even if it contains markup.
Only the synthetic outer `.mtf` body is implicitly Markdown. When a
markup slot should contain Markdown, supply an explicit `$md` child.
Neither the enclosing `$html` nor the `.mtf` extension formats the child.

### Element-specific slots

In the table, text attributes are `String?` unless marked required or given
a different type or default. Numeric attributes marked `U32?`, `I32?` or
`F64?` take a numeric value, not a parsed text body. Browser-specific
semantic validation (for example a valid range or an appropriate input
type) remains the author's responsibility.

| Element | Position 1 | Named slots |
| --- | --- | --- |
| `a` | Required `String` URL | `target`, `rel` |
| `img` | Required `String` URL | `width`, `height` (`U32?`), `loading`, `srcset`, `sizes` |
| `picture`, `figure`, `figcaption` | None | Common only |
| `video` | None | `src`, `poster`, `width`, `height` (`U32?`), `preload`, `crossorigin`. Boolean: `controls`, `autoplay`, `muted`, `media_loop`, `playsinline` |
| `audio` | None | `src`, `preload`, `crossorigin`. Boolean: `controls`, `autoplay`, `muted`, `media_loop` |
| `source` | None | `src`, `srcset`, `type`, `media`, `sizes` |
| `track` | Required `String` URL | `kind`, `srclang`, `label`. Boolean: `default_track` |
| `iframe` | Required `String` URL | `title`, `width`, `height` (`U32?`), `loading`, `allow`, `sandbox`, `referrerpolicy` |
| `canvas` | None | `width`, `height` (`U32?`) |
| `details` | None | `name`. Boolean: `open` |
| `summary` | None | Common only |
| `dialog` | None | Boolean: `open` |
| `form` | None | `action`, `method`, `enctype`, `autocomplete`. Boolean: `novalidate` |
| `label` | None | `for` |
| `input` | None | `type String = "text"`, `name`, `value`, `placeholder`, `autocomplete`. Boolean: `required`, `disabled`, `readonly` |
| `checkbox`, `radio` | None | `name`, `value`. Boolean: `checked`, `required`, `disabled` |
| `button` | None | `type String = "button"`, `name`, `value`, `command`, `commandfor`. Boolean: `disabled` |
| `select` | None | `name`. Boolean: `required`, `disabled`, `multiple` |
| `option` | None | `value`. Boolean: `selected`, `disabled` |
| `optgroup` | None | Required `label String`. Boolean: `disabled` |
| `textarea` | None | `name`, `rows`, `cols` (`U32?`), `placeholder`. Boolean: `required`, `disabled`, `readonly` |
| `fieldset` | None | `name`. Boolean: `disabled` |
| `output` | None | `for`, `name` |
| `time` | None | `datetime` |
| `abbr` | None | `title` |
| `blockquote`, `q` | None | `cite` |
| `del`, `ins` | None | `cite`, `datetime` |
| `ol` | None | `start I32?` |
| `li` | None | `value I32?` |
| `progress` | None | `value F64?`, `max F64?` |
| `meter` | None | Required `value F64`, `min`, `max`, `low`, `high`, `optimum` (`F64?`) |
| `th` | None | `scope`, `colspan`, `rowspan` (`U32?`) |
| `td` | None | `colspan`, `rowspan` (`U32?`) |
| `col`, `colgroup` | None | `span U32?` |

All other elements use only the common slots. Void elements (`hr`, `br`,
`img`, `source`, `track`, `input`, `checkbox`, `radio` and `col`) accept
no child markup. The image's default slot is its required plain-text
alternative, not a child. Treat option labels and textarea bodies as
collecting plain text and escape their complete contents. Other container
bodies accept markup, including canvas fallback content. An iframe has no
authored child slot in v1.

Fix the input type on checkbox and radio. Omit `action` and `method`
unless supplied. Omit the option's `value` so its label supplies the browser
default. Use a supplied empty value to emit `value=""`. An omitted progress
value represents indeterminate progress. Keep intrinsic canvas dimensions
separate from CSS width and height.

Use `type` directly, including as a bare slot key. Qualify it together with
`select` and `checked` against the shared lexical inventory. Do not add
package-local parser changes.

### Boolean inserts

Export a stored whole-value insert for every Boolean marker in the inventory.
Use the same key as the marker, except that `media_loop` emits HTML `loop`
and `default_track` emits HTML `default`. `submit` supplies the button type.
Declare each key only on relevant elements.

```moth
$export
checked #= [in checked, true]

$export
disabled #= [in disabled, true]

$export
controls #= [in controls, true]

$export
media_loop #= [in media_loop, true]

$export
default_track #= [in default_track, true]

$export
submit #= [in type, "submit"]
```

A predicate consumes the value rather than testing whether it was routed.

```moth
-- Attribute pattern, with the other slots omitted.
action_button #String = [$html:
    <button
        type="[$escape_html:[from type String = "button"]]"
        [if from disabled is true: disabled]
    >[from]</button>
]

[action_button, disabled:Unavailable]
[action_button:[in disabled, false]Continue]
```

The same API accepts runtime values on targets which support runtime
predicates and value slots:

```moth
@core/html button
@core/css font

save_button {
    busy Bool -> String
:
    return [button, font.bold:
        [in disabled, busy]
        Save changes
    ]
}
```

### Images and media

The image alternative is a required `String` default value slot
(`[from, String]` without a fallback). Do not default it to empty text.
Pass an explicit empty string for decorative images. A missing alternative
is an error. Preserve the source URL as a typed positional value.

```moth
$export
img #String = [$html:
    <img
        [if from id String? is |identifier|: id="[$escape_html:[identifier]]"]
        [if from class: class="[$escape_html:[from class]]"]
        src="[$escape_html:[from 1 String]]"
        alt="[$escape_html:[from, String]]"
        [if from width U32? is |w|: width="[w]"]
        [if from height U32? is |h|: height="[h]"]
        [if from loading String? is |mode|: loading="[$escape_html:[mode]]"]
        [if from srcset String? is |sources|: srcset="[$escape_html:[sources]]"]
        [if from sizes String? is |sizes_text|: sizes="[$escape_html:[sizes_text]]"]
        [if from style: style="[$escape_html:[from style]]"]
        [from attributes]
    >
]
```

The example uses complete escaping at the receiving element, not at the
call site. The alternative is plain text in either source format.

```moth
[img, @assets/landscape.webp, w_full:
    [in width, 1600]
    [in height, 900]
    [in loading:lazy]
    A mountain landscape at sunrise
]

[img, @assets/decoration.svg, "", w_full]

[picture:
    [source:
        [in media:(max-width: 600px)]
        [in srcset, @assets/landscape_mobile.webp]
    ]

    [img, @assets/landscape.webp, w_full:A mountain landscape at sunrise]
]

[img, @assets/landscape.webp, "Mountain landscape", w_full:
    [in srcset:[@assets/landscape.webp] 1x, [@assets/landscape_hd.webp] 2x]
]
```

The last image uses a composed named value to preserve both resource
anchors. A whole `String` argument works for a variable or simple literal.
Do not pass several loose pieces to the typed alternative.

Video and audio use named `src` slots so their first child source or
fallback is never consumed as a positional URL. Use the same `source`
helper for picture and media. Leave playback defaults and behaviour to the
browser. The preload keyword `none` is supplied as literal text in a colon
body, not as an absent optional value.

```moth
[video, controls, w_full, aspect.video:
    [in src, @assets/demo.mp4]
    [in poster, @assets/preview.webp]
    [in preload:metadata]
]

[video, controls, w_full:
    [source:
        [in src, @assets/demo.webm]
        [in type:video/webm]
    ]

    [source:
        [in src, @assets/demo.mp4]
        [in type:video/mp4]
    ]

    [track, @assets/english.vtt, default_track:
        [in kind:captions]
        [in srclang:en]
        [in label:English]
    ]

    [p:Your browser doesn't support video playback.]
]

[video, autoplay, muted, media_loop, playsinline, w_full, h_full, object_fit.cover:
    [in src, @assets/background.mp4]
]

[audio, controls, w_full:
    [in preload:none]

    [source:
        [in src, @assets/performance.ogg]
        [in type:audio/ogg]
    ]

    [source:
        [in src, @assets/performance.mp3]
        [in type:audio/mpeg]
    ]
]
```

For `sandbox`, an empty *text* value is significant.

```moth
[iframe, "https://example.com/preview", w_full:
    [in title:Interactive preview]
    [in height, 480]
    [in sandbox:]
]

[canvas, w_full:
    [in id:game_canvas]
    [in width, 1280]
    [in height, 720]
    Your browser does not support canvas.
]
```

The iframe emits `sandbox=""`. Omitting the insert or supplying
`[in sandbox, none]` omits the attribute. The same distinction holds for
optional text attributes elsewhere.

### Interactive elements and forms

Keep native disclosure groups and dialog commands as ordinary HTML. A
named group of details needs no accordion runtime. A dialog's `open`
attribute is initially visible but non-modal. Declarative commands rely
on browser support, not a Core JavaScript compatibility layer.

```moth
[section:
    [details, open:
        [in name:faq]
        [summary, font.bold, cursor_pointer:What is Moth?]
        [p:Moth is a statically typed compiled language.]
    ]

    [details:
        [in name:faq]
        [summary, font.bold:What can I build with it?]
        [p:Websites, applications and eventually native software.]
    ]
]

[button:
    [in command:show-modal]
    [in commandfor:release_notes]
    Read release notes
]

[dialog:
    [in id:release_notes]
    [in attributes: aria-label="Release notes"]

    [h2:What's new]
    [p:Typed slots and better diagnostics.]

    [form, flex, justify.end:
        [in method:dialog]
        [button, submit:Close]
    ]
]
```

```moth
[form, flex, flex_col:
    [in class:signup]
    [in action:/subscribe]
    [in method:post]
    [in style, $css "inline":gap: 1rem;]

    [label, flex, flex_col:
        Email address
        [input, required:
            [in type:email]
            [in name:email]
            [in placeholder:you@example.com]
        ]
    ]

    [label, flex, items.center:
        [in style, $css "inline":gap: 0.5rem;]
        [checkbox, required:[in name:terms]]
        I accept the terms and conditions.
    ]

    [button, submit, font.bold:Subscribe]
]
```

### Tables and repeated children

Make `table`, `tr`, `th` and `td` literal markup wrappers. Move the old
automatic table behaviour to `table_rows`, `headers` and `cells`.
`table_rows` declares common table slots plus collecting `header_style`
and `row_style` slots. Route the first row through position 1 and repeat
the remaining rows with a `loop from [String]` slot loop. Emit no row for
an absent first position. Apply header style to the first row and row style
to each subsequent row, regardless of whether the caller used headers or
cells. Emit one style attribute for a supplied row style and omit it
otherwise. Do not compare a slot loop's index to choose the first row.

`headers` and `cells` collect a list of strings and wrap each member in
`th scope="col"` or `td` respectively. Give these repeated helpers only
the collecting `style` key. Per-cell IDs or mixed cell attributes belong
on literal elements.

```moth
$export
headers #String = [$html:
    [loop from [String] |cell|:<th scope="col"[if from style: style="[$escape_html:[from style]]"]>[cell]</th>]
]

$export
cells #String = [$html:
    [loop from [String] |cell|:<td[if from style: style="[$escape_html:[from style]]"]>[cell]</td>]
]

[table_rows, w_full:
    [in header_style, $css "inline":background-color: #eee;]
    [headers:[:Name][:Status]]
    [cells:[:Priya][:Active]]
    [cells:[:Rob][:Inactive]]
]
```

Separate child templates supply separate strings. A grouped child is one
cell or row and a list supplies its members. An empty list yields zero
cells, an explicit empty string yields one empty cell. A direct child loop
occupies one positional group. Use literal `tr` inside an ordinary
template loop when the caller needs one row per iteration.

```moth
Member = (
    name String,
    role String,
    active Bool,
)

members #= [
    Member("Priya", "Developer", true),
    Member("Rob", "Designer", false),
    Member("Emmy", "Developer", true),
]

[table, w_full:
    [thead:
        [tr:[headers:[:Name][:Role][:Status]]]
    ]

    [tbody:
        [loop members |member|:
            [tr:
                [td:[member.name]]
                [td:[member.role]]
                [td:
                    [if member.active:Active]
                    [if not member.active:Inactive]
                ]
            ]
        ]
    ]
]
```

Use literal elements for captions, row or column spans, scoped row
headers and heterogeneous cells. Do not add index comparisons, computed
conditions or per-item subloops to slot loops for this package.

In `.mtf`, mark Markdown cells individually to keep the intended grouping.
The first cell below supplies plain text. The second supplies a rendered
paragraph. Neither choice changes the number of cells.

```moth
[cells:[:Plain][$md:**Published** at @/docs (Documentation).]]
```

## Inline CSS

Keep the everyday layout utilities flat and group related alternatives
in one level of constant anonymous Custom Types. Each member holds a
stored `in style` insert with one complete CSS declaration ending in a
semicolon. Migrate the six existing constants under `text` without
aliases.

### Flat utilities (27)

| Exports | Declarations |
| --- | --- |
| `block`, `inline`, `inline_block`, `display_none` | `display: block/inline/inline-block/none` |
| `flex`, `inline_flex`, `grid` | `display: flex/inline-flex/grid` |
| `flex_row`, `flex_col` | `flex-direction: row/column` |
| `flex_1`, `flex_none` | `flex: 1/none` |
| `shrink_0` | `flex-shrink: 0` |
| `flex_wrap`, `flex_nowrap` | `flex-wrap: wrap/nowrap` |
| `whitespace_nowrap` | `white-space: nowrap` |
| `w_full`, `w_auto` | `width: 100%/auto` |
| `h_full`, `h_auto` | `height: 100%/auto` |
| `max_w_full`, `min_w_0` | `max-width: 100%`, `min-width: 0` |
| `relative`, `absolute`, `fixed`, `sticky` | `position: relative/absolute/fixed/sticky` |
| `box_border` | `box-sizing: border-box` |
| `cursor_pointer` | `cursor: pointer` |

### Grouped utilities (39 members)

| Group | Members | Declaration |
| --- | --- | --- |
| `text` | `left`, `center`, `right`, `justify` | `text-align` |
| `text` | `smaller`, `medium`, `larger` | `font-size` (CSS keywords) |
| `text` | `underline`, `no_decoration`, `line_through` | `text-decoration: underline/none/line-through` |
| `font` | `bold`, `normal` | `font-weight: 700/400` |
| `font` | `italic`, `not_italic` | `font-style: italic/normal` |
| `items` | `start`, `center`, `end`, `stretch`, `baseline` | `align-items: flex-start/center/flex-end/stretch/baseline` |
| `justify` | `start`, `center`, `end`, `between`, `around`, `evenly` | `justify-content: flex-start/center/flex-end/space-between/space-around/space-evenly` |
| `overflow` | `auto`, `hidden`, `visible`, `scroll` | `overflow` |
| `overflow` | `x_auto`, `y_auto`, `x_hidden`, `y_hidden` | `overflow-x` or `overflow-y` with `auto` or `hidden` |
| `object_fit` | `cover`, `contain`, `fill`, `scale_down` | `object-fit: cover/contain/fill/scale-down` |
| `aspect` | `square`, `video` | `aspect-ratio: 1 / 1` or `16 / 9` |

One additional export, `style_text`, completes styles into an ordinary
`String`. No selector DSL, spacing or colour scale, responsive variants,
animation, shadows or typography system in v1. Use ordinary CSS for
arbitrary values and stylesheet files for selectors and shared rules.

```moth
$export
flex #= [in style, $css "inline":display: flex;]

$export
flex_col #= [in style, $css "inline":flex-direction: column;]

$export
items #= (
    start = [in style, $css "inline":align-items: flex-start;],
    center = [in style, $css "inline":align-items: center;],
    end = [in style, $css "inline":align-items: flex-end;],
    stretch = [in style, $css "inline":align-items: stretch;],
    baseline = [in style, $css "inline":align-items: baseline;],
)

$export
aspect #= (
    square = [in style, $css "inline":aspect-ratio: 1 / 1;],
    video = [in style, $css "inline":aspect-ratio: 16 / 9;],
)

$export
style_text #String = [:[from style]]
```

The element emits one style attribute. Preserve declaration order and
duplicates, including conflicting declarations. CSS decides which applies.
Never store unresolved structural inserts in ordinary collection elements
or return them from runtime functions.

```moth
@core/html nav, a, div
@core/css flex, items, justify, font, text, style_text

toolbar #= [in style:
    [style_text, flex, items.center, justify.between:]
    [$css "inline":
        gap: 1rem;
        padding: 1rem 2rem;
    ]
]

[nav, toolbar:
    [a, "/", font.bold, text.no_decoration:Moth]

    [div, flex, items.center:
        [in style, $css "inline":gap: 1rem;]
        [a, "/docs", text.no_decoration:Documentation]
        [a, "/downloads", text.no_decoration:Downloads]
    ]
]
```

### Combined layout

```moth
@core/html section, article, div, h2, h3, img, a
@core/css grid, flex, flex_col, flex_1, w_full,
    aspect, object_fit, font, style_text

article_card #= [in style:
    [style_text, flex, flex_col:]
    [$css "inline":
        border: 1px solid #ddd;
        border-radius: 0.75rem;
        overflow: hidden;
    ]
]

[section:
    [h2:Development articles]

    [div, grid:
        [in style, $css "inline":
            grid-template-columns: repeat(auto-fit, minmax(260px, 1fr));
            gap: 1.5rem;
        ]

        [article, article_card:
            [img, @assets/compiler.webp, w_full, aspect.video, object_fit.cover:The Moth compiler]

            [div, flex, flex_col, flex_1:
                [in style, $css "inline":
                    padding: 1.25rem;
                    gap: 0.5rem;
                ]

                [h3:Building a compiler]
                [$md:From **source code** to executable programs.]
                [a, "/articles/compiler", font.bold:Read article]
            ]
        ]
    ]
]
```

## Delivery

The HTML template prerequisite gate in the
[roadmap](../../roadmap.md) owns compiler qualification before any package
expansion. Require complete escaping, template correctness, supported
static paths and HTML-JS runtime support. Experimental HTML-Wasm runtime
limitations block full support on that backend only, not package delivery.
The package remains paused even after those prerequisites pass until the
programme is explicitly resumed. The examples above use the accepted
surface, not the existing package exports. Qualify equivalent local and
imported wrappers during the prerequisite gate. Compile the complete
examples against the real exports during the package slice.

- [ ] Refresh the baseline and inventory all current consumers and prelude
  collisions. Use the delivered lexical policy, including `type`.
- [ ] Implement common elements, typed values, guards and all stored CSS
  inserts with ordinary source. Complete the media, interactive, form and
  literal table helpers, then the three repeated table helpers.
- [ ] Migrate all first-party consumers in the same cutover: `large`,
  old alignment and size constants, old automatic `table`, `td` and
  `th` applications, omitted image alternatives and changes in scalar
  argument types. Check `.mtf` prelude names and explicit imports, including
  local names that would now collide. No legacy names, aliases or shims.
- [ ] Publish the accurate `@core/html` and `@core/css` references and
  packages and builders progress rows with the implementation. Include
  supported target and browser boundaries. Document experimental
  HTML-Wasm runtime limitations until the shared backend implements those
  paths. Do not claim unsupported coverage or wait for it to deliver the
  package slice.
- [ ] Extend the existing package/template integration owners and cover
  the inventory through explicit imports, facade re-exports, groups and
  `.mtf` prelude. Assert actual rendered output and resource artifacts,
  not compilation alone. Include empty/absent values, negative diagnostics,
  one style attribute in source order and correct immediate receiver routing.
  Qualify static paths on supported backends and runtime output on HTML-JS.
  Assert expected target rejections on unsupported experimental Wasm paths.
- [ ] Run the package programme's phase gate and the documentation release
  build. Remove superseded planning detail after publication and validation.

Generated route integration is qualified with the compiler prerequisite gate.
No package-specific routing or eager stringification is needed. The
builder alone owns URL placement and optional release output optimisation.
