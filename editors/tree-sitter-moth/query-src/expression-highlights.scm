; Match authored operand positions without guessing name resolution.
[
  (binary_expression left: (identifier) @variable)
  (binary_expression . left: _ . (comment)* . operator: _ . (comment)* . right: (identifier) @variable)
  (unary_expression operator: _ . (comment)* . operand: (identifier) @variable)
  (receive_expression operator: _ . (comment)* . operand: (identifier) @variable)
  (cast_expression "cast" . (comment)* . operand: (identifier) @variable)
  (copy_expression "copy" . (comment)* . operand: (identifier) @variable)
  (exclusive_access operator: _ . (comment)* . operand: (identifier) @variable)
  (option_propagation operand: (identifier) @variable)
  (member receiver: (identifier) @variable . (comment)* . "." . (comment)* . name: (identifier))
  (named_argument operator: (field_separator) . (comment)* . value: (identifier) @variable)
]
((grouped_expression "(" . (comment)* . value: (identifier) @variable . (comment)* . ")" @_group_close)
 (#eq? @_group_close ")"))
((arguments ["(" ","] @_argument_boundary . (comment)* . (identifier) @variable ")" @_argument_close)
 (#eq? @_argument_close ")"))

; A qualified call selects the same node. Its later call capture takes priority.
(qualified_reference provider: (provider_path) . (comment)* . name: (identifier) @variable)
[
  (record_field operator: (field_separator) . (comment)* . value: (identifier) @variable)
  (map_entry . key: (identifier) @variable . (comment)* . operator: (map_separator) . (comment)* . value: _)
  (map_entry operator: (map_separator) . (comment)* . value: (identifier) @variable)
  (if_header "if" . (comment)* . condition: (identifier) @variable)
  (option_condition . value: (identifier) @variable . (comment)* . "is")
  (loop_header "loop" . (comment)* . start: (identifier) @variable . (comment)* . "to")
  (loop_header "to" . (comment)* . end: (identifier) @variable)
  (loop_header "loop" . (comment)* . source: (identifier) @variable)
  (loop_header "by" . (comment)* . step: (identifier) @variable)
]

(binary_expression operator: [(symbolic_operator) "is" "and" "or"] @operator)
(comparison_operator ["is" "not"] @operator)
(unary_expression operator: _ @operator)
(receive_expression operator: _ @operator)
(exclusive_access operator: _ @operator)
[(option_propagation "?" @operator) (error_propagation "!" @operator)]
["copy" "cast"] @keyword
; Dot syntax supplies a projection role even when its parent is a call.
; The later method-call capture is more specific, not a resolved receiver type.
(member "." . (comment)* . name: (identifier) @variable.member)
(call callee: [
  (identifier) @function.call
  (member "." . (comment)* . name: (identifier) @function.method.call)
  (qualified_reference name: (identifier) @function.call)
])
(named_argument name: (identifier) @property)
(choice_expression type: (identifier) @type)
(choice_expression variant: (identifier) @constructor arguments: (arguments))
(choice_expression variant: (identifier) @constant.enum !arguments)
((provider_path) @module
 (#not-eq? @module "@project"))
((provider_path) @module.builtin
 (#eq? @module.builtin "@project"))
[(file_path) (site_root_url)] @string.special.path
["." "::"] @punctuation.delimiter
