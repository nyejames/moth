; Indent heads and their code children, not raw bodies.
(construction !separator open: "[" @start close: "]" @end) @indent
(construction open: "[" @start head: (construction_head) separator: ":" @end body: (template_body)) @indent
(arguments "(" @start ")" @end) @indent
(grouped_expression "(" @start ")" @end) @indent
(record "(" @start ")" @end) @indent
