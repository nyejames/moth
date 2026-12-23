; Indent heads and their code children, not raw bodies.
(construction !separator open: "[" @start close: "]" @end) @indent
(construction open: "[" @start head: (construction_head) separator: ":" @end body: (template_body)) @indent
(arguments "(" @start ")" @end) @indent
(grouped_expression "(" @start ")" @end) @indent
(record "(" @start ")" @end) @indent
(type_body "(" @start ")" @end) @indent

(function_definition open: "{" @start close: "}" @end) @indent
(closure_expression open: "{" @start close: "}" @end) @indent
(callback_signature "{" @start "}" @end) @indent
(statement_block "{" @start "}" @end) @indent
(else_clause "else" @outdent)
(else_clause "else" @start) @indent
(catch_body "{" @start "}" @end) @indent
(match_expression "{" @start "}" @end) @indent
(select_statement "{" @start "}" @end) @indent
(match_arm ":" @start body: (match_arm_body)) @indent
(when_arm ":" @start body: (match_arm_body)) @indent
(match_else_arm ":" @start body: (match_arm_body)) @indent
(trait_declaration "{" @start "}" @end) @indent
(pattern_payload "|" @start "|" @end) @indent
