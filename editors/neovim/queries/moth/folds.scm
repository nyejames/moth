; Both delimiters must be authored, not zero-width recovery tokens.
([
  (function_definition open: "{" @_delimiter close: "}" @_delimiter)
  (closure_expression open: "{" @_delimiter close: "}" @_delimiter)
  (callback_signature "{" @_delimiter "}" @_delimiter)
  (statement_block "{" @_delimiter "}" @_delimiter)
  (catch_body "{" @_delimiter "}" @_delimiter)
  (match_expression "{" @_delimiter "}" @_delimiter)
  (select_statement "{" @_delimiter "}" @_delimiter)
  (trait_declaration "{" @_delimiter "}" @_delimiter)
  (type_body "(" @_delimiter ")" @_delimiter)
  (pattern_payload "|" @_delimiter "|" @_delimiter)
  (collection_type "[" @_delimiter "]" @_delimiter)
  (fixed_collection_type "[" @_delimiter "]" @_delimiter)
  (map_type "[" @_delimiter "]" @_delimiter)
  (construction !separator open: "[" @_delimiter close: "]" @_delimiter)
  (arguments "(" @_delimiter ")" @_delimiter)
  (grouped_expression "(" @_delimiter ")" @_delimiter)
  (record "(" @_delimiter ")" @_delimiter)
] @fold
 (#lua-match? @_delimiter "."))

; Use the same Markdown body modes as highlighting, including documentation.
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
 (#moth-body? @_body "doc"))
