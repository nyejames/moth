; Zed joins same-kind captures within a match. Anchor the first and last
; named children to keep intervening punctuation without either delimiter.
(function_definition
  separator: ":" . (_)? @function.inside (_)? @function.inside . close: "}") @function.around
(closure_expression
  separator: ":" . (_)? @function.inside (_)? @function.inside . close: "}") @function.around
(trait_requirement) @function.around

(custom_type_declaration
  definition: (type_body "(" . (_)? @class.inside (_)? @class.inside . ")")) @class.around
(trait_declaration "{" . (_)? @class.inside (_)? @class.inside . "}") @class.around

[(comment) (documentation_comment)] @comment.around
