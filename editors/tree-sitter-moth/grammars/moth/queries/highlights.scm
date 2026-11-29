(comment) @comment
(string) @string
(character) @character
[(string (escape_sequence) @string.escape)
 (character (escape_sequence) @string.escape)]
(number) @number
(float) @number.float
(boolean) @boolean
(none) @constant.builtin
(record_field name: (identifier) @property)
(field_separator) @operator
(map_separator) @operator
["(" ")" "[" "]"] @punctuation.bracket
"," @punctuation.delimiter
"=" @operator
(template_text) @string
(note_body) @comment
(formatter_directive ["$html" "$css" "$md" "$raw" "$escape_html"] @keyword.directive)
"$code" @keyword.directive
(note_directive) @keyword.directive
":" @punctuation.delimiter
(binding name: (identifier) @variable)
(binding name: (identifier) @constant operator: "#=")
(builtin_type) @type.builtin
(type_name (identifier) @type)
["#=" "~=" "#" "~"] @operator
"$doc" @keyword.directive
