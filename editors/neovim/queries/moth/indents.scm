; inherits: moth_template

[
  (function_definition open: "{" @open close: "}" @close)
  (closure_expression open: "{" @open close: "}" @close)
  (callback_signature "{" @open "}" @close)
  (statement_block "{" @open "}" @close)
  (catch_body "{" @open "}" @close)
  (match_expression "{" @open "}" @close)
  (select_statement "{" @open "}" @close)
  (trait_declaration "{" @open "}" @close)
  (type_body "(" @open ")" @close)
  (pattern_payload "|" @open "|" @close)
  (collection_type "[" @open "]" @close)
  (fixed_collection_type "[" @open "]" @close)
  (map_type "[" @open "]" @close)
  (match_arm ":" @open)
  (when_arm ":" @open)
  (match_else_arm ":" @open)
] @indent

(statement_block (else_clause "else" @align))
(function_definition separator: ":" @align)
