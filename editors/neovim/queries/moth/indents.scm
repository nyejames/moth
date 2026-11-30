; inherits: moth_template

[
  (statement_block "{" @open "}" @close)
  (catch_body "{" @open "}" @close)
  (match_expression "{" @open "}" @close)
  (choice_declaration "{" @open "}" @close)
  (trait_declaration "{" @open "}" @close)
  (parameters "|" @open "|" @close)
  (field_list "|" @open "|" @close)
  (pattern_payload "(" @open ")" @close)
  (collection_type "[" @open "]" @close)
  (fixed_collection_type "[" @open "]" @close)
  (map_type "[" @open "]" @close)
  (match_arm ":" @open)
  (match_else_arm ":" @open)
] @indent

(statement_block (else_clause "else" @align))
