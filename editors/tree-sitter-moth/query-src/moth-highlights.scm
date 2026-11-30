(binding name: (identifier) @variable)
(binding name: (identifier) @constant operator: "#=")
(builtin_type) @type.builtin
(type_name (identifier) @type)
["#=" "~=" "#" "~"] @operator
"$doc" @keyword.directive
"catch" @keyword.exception
"then" @keyword
(catch_expression binding: (identifier) @variable.parameter)
(binding name: (identifier) @constant type: (type_annotation "#"))
(function_signature name: (identifier) @function)
(parameters) @punctuation.bracket
["{" "}"] @punctuation.bracket
(optional_type operator: "?" @operator)
(error_return_slot operator: "!" @operator)
(never_return operator: "!" @operator)
"->" @operator
"of" @keyword.type
