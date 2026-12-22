; Upstream highlights custom properties, but not plain declaration values.
((declaration (plain_value) @constant)
 (#not-match? @constant "^--"))
