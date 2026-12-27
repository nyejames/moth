[(string (unicode_escape) @string.escape)
 (character (unicode_escape) @string.escape)]
(nominal_record type: (identifier) @constructor)
(choice_literal type: (identifier) @type)
(choice_literal variant: (identifier) @constructor arguments: (arguments))
(choice_literal variant: (identifier) @constant.enum !arguments)
"::" @punctuation.delimiter
(map "->" @operator)
