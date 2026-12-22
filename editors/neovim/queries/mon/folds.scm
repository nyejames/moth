([
  (arguments "(" @_delimiter ")" @_delimiter)
  (record "(" @_delimiter ")" @_delimiter)
  (sequence "[" @_delimiter "]" @_delimiter)
  (map "[" @_delimiter "]" @_delimiter)
] @fold
 (#lua-match? @_delimiter "."))
