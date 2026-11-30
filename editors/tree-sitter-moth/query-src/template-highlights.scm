(template_text) @string
; Anchor a simple interpolation so a recovered tag name is not a Moth variable.
(construction
  open: "[" .
  head: (construction_head . (identifier) @variable .) .
  close: "]"
  !separator)
(construction body: (note_body) @comment)
(ERROR (note_body) @comment)
(formatter_directive ["$html" "$css" "$md" "$raw" "$escape_html"] @keyword.directive)
(code_directive "$code" @keyword.directive)
[(note_directive) (fresh_directive)] @keyword.directive
(slot_directive "$slot" @keyword.directive)
(insert_directive "$in" @keyword.directive)
(supplied_directive "$supplied" @keyword.directive)
(before_directive "$before" @keyword.directive)
(after_directive "$after" @keyword.directive)
[
  (slot_directive target: (identifier) @label)
  (insert_directive target: (identifier) @label)
  (supplied_directive target: (identifier) @label)
]
(construction separator: ":" @punctuation.delimiter)
(option_condition "is" @operator name: (identifier) @variable.parameter)
(loop_bindings [(identifier) @variable.parameter])
(if_header "if" @keyword.conditional)
(loop_header ["loop" "to" "by"] @keyword.repeat)
(loop_header inclusive: "&" @operator)
"|" @punctuation.bracket
