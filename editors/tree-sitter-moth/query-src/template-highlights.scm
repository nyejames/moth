(template_text) @string
; Include comment trivia without letting recovery stand in for the opening bracket.
(construction
  open: "[" . (comment)* .
  head: (construction_head . (identifier) @variable) . (comment)* .
  [separator: ":" close: "]"])
(construction
  open: "[" . (comment)* .
  head: (construction_head "," @_head_separator . (comment)* . (identifier) @variable) . (comment)* .
  [separator: ":" close: "]"])
(spread_expression ".." @operator)
(spread_expression operand: (identifier) @variable)
(formatter_directive ["$html" "$css" "$md" "$raw" "$escape_html"] @keyword.directive)
(code_directive "$code" @keyword.directive)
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
(construction head: "->" @operator)
"=" @operator
(option_condition "is" @operator name: (identifier) @variable.parameter)
(option_condition qualifier: "~" @operator)
(choice_condition value: (identifier) @variable)
(choice_condition "is" @operator)
(variant_pattern type: (identifier) @type)
(variant_pattern variant: (identifier) @constant.enum)
(payload_capture qualifier: "~" @operator)
; A shorthand payload field also names the local capture.
(payload_capture field: (identifier) @variable.parameter !name)
(payload_capture field: (identifier) @property "as" @keyword name: (identifier) @variable.parameter)
(loop_bindings [(identifier) @variable.parameter])
(if_header "if" @keyword.conditional)
(loop_header ["loop" "to" "through" "by"] @keyword.repeat)
"|" @punctuation.bracket
