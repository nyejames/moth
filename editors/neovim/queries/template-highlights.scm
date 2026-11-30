; A listing with no selector uses neutral code styling, not an injected parser.
((construction
  head: (construction_head formatter: (code_directive !operand))
  body: (listing_body) @markup.raw)
 (#moth-body? @markup.raw "explicit"))
