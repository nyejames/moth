[
  (binding value: (identifier) @variable)
  (multi_binding value: (identifier) @variable)
  (assignment value: (identifier) @variable)
  (return_statement value: (identifier) @variable)
  (parameter default: (identifier) @variable)
  (field_declaration default: (identifier) @variable)
  (catch_expression protected: (identifier) @variable)
  (catch_expression fallback: (identifier) @variable)
  (then_statement value: (identifier) @variable)
  (inline_else_clause value: (identifier) @variable)
  (choice_condition value: (identifier) @variable)
  (match_expression subject: (identifier) @variable)
  (match_arm guard: (identifier) @variable)
  (when_arm guard: (identifier) @variable)
  (send_statement value: (identifier) @variable)
  (send_statement channel: (identifier) @variable)
  (send_expression value: (identifier) @variable)
  (send_expression channel: (identifier) @variable)
]

; A compile-time binding has one name role, whether # is attached to a type or =.
(binding name: (identifier) @variable !type operator: ["=" "~="])
(binding name: (identifier) @variable type: (type_annotation !qualifier) operator: "=")
(binding name: (identifier) @variable type: (type_annotation qualifier: "~") operator: "=")
(binding name: (identifier) @constant operator: "#=")
(binding name: (identifier) @constant type: (type_annotation qualifier: "#"))
(multi_binding target: (binding_target name: (identifier) @variable))
(binding operator: ["#=" "~="] @operator)
(assignment operator: (assignment_operator) @operator)
(type_annotation qualifier: ["#" "~"] @operator)

[
  (custom_type_declaration name: (identifier) @type.definition)
  (generic_declaration name: (identifier) @type.definition)
  (type_alias name: (identifier) @type.definition "as" @keyword.type)
]
(choice_variant name: (identifier) @constant.enum)
(field_declaration name: (identifier) @property)
(generic_parameters "of" @keyword.type)
(generic_parameter name: (identifier) @type.parameter)
(trait_declaration name: (identifier) @type.trait)
(trait_requirement name: (identifier) @function.method (callable_head))
(trait_requirement name: (identifier) @property type: (_))
(trait_self_type) @type.builtin
(trait_receiver qualifier: "~" @operator)

(constraint_clause "must" @keyword name: (identifier) @constant)

(function_definition name: (identifier) @function)
(function_definition name: (identifier) @function.method
  signature: (callable_head (receiver_parameter)))
(function_definition qualifier: "#" @operator)
(function_definition separator: ":" @punctuation.delimiter)
(closure_expression separator: ":" @punctuation.delimiter)
(parameter name: (identifier) @variable.parameter)
(parameter qualifier: "~" @operator)
(closure_head parameter: (identifier) @variable.parameter)
(callback_signature "into" @keyword retention: (identifier) @label)
(receiver_parameter name: "this" @variable.builtin)
((identifier) @variable.builtin
 (#eq? @variable.builtin "this"))
(receiver_parameter qualifier: "~" @operator)
(return_contract "->" @operator)
(error_return_slot operator: "!" @operator)
(never_return operator: "!" @operator)

(catch_expression ["catch" "then"] @keyword.exception)
(catch_expression binding: (identifier) @variable.parameter)
(send_statement "catch" @keyword.exception)
(send_statement binding: (identifier) @variable.parameter)

; Only direct source statement shapes can be the compiler's assert intrinsic.
([
  (source_file (call callee: (identifier) @function.builtin))
  (function_definition body: (call callee: (identifier) @function.builtin))
  (statement_block (call callee: (identifier) @function.builtin))
  (catch_body (call callee: (identifier) @function.builtin))
  (else_clause (call callee: (identifier) @function.builtin))
  (match_arm_body (call callee: (identifier) @function.builtin))
  (annotated_declaration target: (call callee: (identifier) @function.builtin))
  (annotated_statement target: (call callee: (identifier) @function.builtin))
]
 (#eq? @function.builtin "assert"))

["{" "}"] @punctuation.bracket
(match_expression "if" @keyword.conditional)
(select_statement "if" @keyword.conditional)
(match_arm ["case" "if"] @keyword.conditional)
(match_arm ":" @punctuation.special)
(when_arm ["when" "if"] @keyword.conditional)
(when_arm binding: (identifier) @variable.parameter)
(when_arm ":" @punctuation.special)
(match_else_arm "else" @keyword.conditional ":" @punctuation.special)
[
  (else_clause "else" @keyword.conditional ":" @punctuation.special)
  (inline_else_clause "else" @keyword.conditional)
  (then_statement "then" @keyword.conditional)
]
(choice_condition "is" @operator)
(relational_pattern operator: (symbolic_operator) @operator)
(option_pattern name: (identifier) @variable.parameter)
(variant_pattern type: (identifier) @type)
(variant_pattern variant: (identifier) @constant.enum)
; A shorthand payload field also names the local capture.
(payload_capture field: (identifier) @variable.parameter !name)
(payload_capture field: (identifier) @property "as" @keyword name: (identifier) @variable.parameter)
[(break_statement) (continue_statement)] @keyword.repeat
(return_statement ["return" "return!"] @keyword.return)
(binding "into" @keyword region: (identifier) @label)
(spawn_statement ">>" @operator)
(send_statement ">>" @operator)
(send_expression ">>" @operator)

(dependency_clause alias: (identifier) @module)
(dependency_selection name: (identifier) @variable)
(dependency_selection alias: (identifier) @variable)
[
  (dependency_clause "as" @keyword.import)
  (dependency_selection "as" @keyword.import)
]
[(invalid_dependency_name) (invalid_configuration_name)] @error

(documentation_comment "--[" @comment.documentation close: "]" @comment.documentation)
(documentation_comment separator: ":" @punctuation.delimiter)

[
  (export_directive "$export" @keyword.directive)
  (configuration_directive) @keyword.directive
  (fast_math_directive) @keyword.directive
  (runtime_directive) @keyword.directive
  (region_directive "$region" @keyword.directive)
  (test_directive) @keyword.directive
  (unknown_source_directive) @keyword.directive
]
(region_directive name: (identifier) @label)
(export_route) @string.special.path
; The marker is invalid, not its authored operand or a sibling declaration.
(invalid_source_annotations [
  (export_directive "$export" @error)
  (configuration_directive) @error
  (fast_math_directive) @error
  (runtime_directive) @error
  (region_directive "$region" @error)
  (test_directive) @error
  (unknown_source_directive) @error
])
(ERROR [
  (export_directive "$export" @error)
  (configuration_directive) @error
  (fast_math_directive) @error
  (runtime_directive) @error
  (region_directive "$region" @error)
  (test_directive) @error
  (unknown_source_directive) @error
])
