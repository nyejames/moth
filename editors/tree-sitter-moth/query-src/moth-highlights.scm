(binding name: (identifier) @variable)
(binding name: (identifier) @constant operator: "#=")
(builtin_type) @type.builtin
(type_name (identifier) @type)
["#=" "~=" "#" "~"] @operator
"$doc" @keyword.directive
