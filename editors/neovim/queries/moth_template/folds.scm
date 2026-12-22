; Only authored Moth delimiters are foldable. Raw, discarded and guest
; text do not define Moth fold boundaries.
([
  (construction !separator open: "[" @_delimiter close: "]" @_delimiter)
  (arguments "(" @_delimiter ")" @_delimiter)
  (grouped_expression "(" @_delimiter ")" @_delimiter)
  (record "(" @_delimiter ")" @_delimiter)
] @fold
 (#lua-match? @_delimiter "."))

; Use the same Markdown body modes as highlighting, even inside guest or raw text.
((construction
   open: "[" @_delimiter
   head: (construction_head formatter: (formatter_directive "$md"))
   separator: ":" @_delimiter
   body: (template_body) @_body
   close: "]" @_delimiter) @fold
 (#lua-match? @_delimiter ".")
 (#moth-body? @_body "explicit"))

((construction
   open: "[" @_delimiter
   separator: ":" @_delimiter
   body: (template_body) @_body
   close: "]" @_delimiter) @fold
 (#lua-match? @_delimiter ".")
 (#moth-body? @_body "implicit"))
