; Negative control for the runtime range test, not a registered injection query.
; Do not set injection.combined: unrelated template bodies must stay separate.
((construction
  head: (construction_head formatter: (formatter_directive "$html"))
  body: (template_body (template_text) @injection.content))
 (#set! injection.language "html"))

((construction
  head: (construction_head formatter: (formatter_directive "$css"))
  body: (template_body (template_text) @injection.content))
 (#set! injection.language "css"))

((construction
  head: (construction_head formatter: (code_directive operand: (string) @_language))
  body: (listing_body) @injection.content)
 (#eq? @_language "\"moth\"")
 (#set! injection.language "moth")
 (#set! injection.include-children))
