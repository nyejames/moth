; Zed joins same-kind captures within a match. Anchor the first and last
; named children to keep intervening punctuation without either delimiter.
(function_definition
  body: (statement_block "{" . (_)? @function.inside (_)? @function.inside . "}")) @function.around
(trait_requirement) @function.around

(struct_declaration
  fields: (field_list "|" . (_)? @class.inside (_)? @class.inside . "|")) @class.around
(choice_declaration "{" . (_)? @class.inside (_)? @class.inside . "}") @class.around
(trait_declaration "{" . (_)? @class.inside (_)? @class.inside . "}") @class.around

(comment) @comment.around
