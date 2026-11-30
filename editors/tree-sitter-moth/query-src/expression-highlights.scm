(binary_expression operator: [(symbolic_operator) "is" "and" "or"] @operator)
(comparison_operator ["is" "not"] @operator)
(unary_expression operator: _ @operator)
(exclusive_access operator: _ @operator)
[(option_propagation "?" @operator) (error_propagation "!" @operator)]
["copy" "cast"] @keyword
(member name: (identifier) @variable.member)
(call callee: [
  (identifier) @function.call
  (member name: (identifier) @function.call)
  (qualified_reference name: (identifier) @function.call)
])
(named_argument name: (identifier) @property)
(choice_expression type: (identifier) @type)
(choice_expression variant: (identifier) @constructor arguments: (arguments))
(choice_expression variant: (identifier) @constant.enum !arguments)
(provider_path) @module
[(file_path) (site_root_url)] @string.special.path
["." "::"] @punctuation.delimiter
