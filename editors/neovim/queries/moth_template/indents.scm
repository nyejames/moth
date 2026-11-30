[
  (construction !separator open: "[" @open close: "]" @close)
  (construction open: "[" @open separator: ":" @close)
  (arguments "(" @open ")" @close)
  (grouped_expression "(" @open ")" @close)
  (record "(" @open ")" @close)
] @indent

(construction separator: ":" @separator) @opaque
(ERROR) @opaque
