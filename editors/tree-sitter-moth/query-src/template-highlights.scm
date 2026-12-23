(template_text) @string
; Include comment trivia without letting recovery stand in for the opening bracket.
(construction
  open: "[" . (comment)* .
  head: (construction_head . (comment)* . (identifier) @variable) . (comment)* .
  [separator: ":" close: "]"])
(construction
  open: "[" . (comment)* .
  head: (construction_head "," @_head_separator . (comment)* . (identifier) @variable) . (comment)* .
  [separator: ":" close: "]"])
(construction body: (note_body) @comment)
(ERROR (note_body) @comment)
(formatter_directive ["$html" "$css" "$md" "$raw" "$escape_html"] @keyword.directive)
(code_directive "$code" @keyword.directive)
(note_directive) @keyword.directive
[
  (formatter_directive operand: (identifier) @variable)
  (code_directive operand: (identifier) @variable)
  (slot_read default: (identifier) @variable)
]
[(slot_read "from" @keyword) (slot_guard "from" @keyword) (slot_insert "in" @keyword)]
(slot_guard "if" @keyword.conditional)
(slot_guard "is" @operator)
(slot_guard name: (identifier) @variable.parameter)
(slot_source "from" @keyword.repeat)
[
  (slot_read target: (identifier) @label)
  (slot_insert target: (identifier) @label)
  (slot_guard target: (identifier) @label)
  (slot_source target: (identifier) @label)
]
; Both roots spell slot types with the source type syntax.
(builtin_type) @type.builtin
(type_name (identifier) @type)
(qualified_type (identifier) @module . ".")
(qualified_type (identifier) @type .)
(generic_type "of" @keyword.type)
(optional_type operator: "?" @operator)
(construction separator: ":" @punctuation.delimiter)
(option_condition "is" @operator name: (identifier) @variable.parameter)
(loop_bindings [(identifier) @variable.parameter])
(if_header "if" @keyword.conditional)
(loop_header ["loop" "to" "by"] @keyword.repeat)
(loop_header inclusive: "&" @operator)
"|" @punctuation.bracket
