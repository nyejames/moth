(comment) @comment
(string) @string
(character) @character
[(string [(escape_sequence) (unicode_escape)] @string.escape)
 (character [(escape_sequence) (unicode_escape)] @string.escape)]
(number) @number
(float) @number.float
(boolean) @boolean
(none) @constant.builtin
(record_field name: (identifier) @property)
(nominal_record type: (identifier) @constructor)
(choice_literal type: (identifier) @type)
(choice_literal variant: (identifier) @constructor arguments: (arguments))
(choice_literal variant: (identifier) @constant.enum !arguments)
(field_separator) @operator
(map_separator) @operator
["(" ")" "[" "]"] @punctuation.bracket
["," "::"] @punctuation.delimiter
"=" @operator
