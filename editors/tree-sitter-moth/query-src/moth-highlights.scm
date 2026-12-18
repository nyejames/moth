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
  (struct_declaration name: (identifier) @type.definition)
  (choice_declaration name: (identifier) @type.definition)
  (type_alias name: (identifier) @type.definition "as" @keyword.type)
]
(choice_variant name: (identifier) @constant.enum)
(field_declaration name: (identifier) @property)
(field_declaration qualifier: "~" @operator)
(builtin_type) @type.builtin
(type_name (identifier) @type)
(qualified_type (identifier) @module . ".")
(qualified_type (identifier) @type .)
(generic_parameters "type" @keyword.type)
(generic_parameter name: (identifier) @type.parameter)
(generic_parameter ["is" "and"] @keyword.type)
(generic_type "of" @keyword.type)
(trait_declaration name: (identifier) @type.trait "must" @keyword.type)
(trait_conformance type: (type_name) @type "must" @keyword.type)
(trait_reference) @type.trait
(trait_self_type) @type.builtin
(trait_receiver qualifier: "~" @operator)

(function_signature name: (identifier) @function)
[
  (method_signature name: (identifier) @function.method)
  (trait_requirement name: (identifier) @function.method)
]
[
  (function_signature qualifier: "#" @operator)
  (method_signature qualifier: "#" @operator)
]
(parameter name: (identifier) @variable.parameter)
(parameter qualifier: "~" @operator)
(receiver_parameter name: "this" @variable.builtin)
((identifier) @variable.builtin
 (#eq? @variable.builtin "this"))
(receiver_parameter qualifier: "~" @operator)
(return_contract "->" @operator)
(optional_type operator: "?" @operator)
(error_return_slot operator: "!" @operator)
(never_return operator: "!" @operator)

(catch_expression ["catch" "then"] @keyword.exception)
(catch_expression binding: (identifier) @variable.parameter)

; Only direct source statement shapes can be the compiler's assert intrinsic.
([
  (source_file (call callee: (identifier) @function.builtin))
  (statement_block (call callee: (identifier) @function.builtin))
  (catch_body (call callee: (identifier) @function.builtin))
  (else_clause (call callee: (identifier) @function.builtin))
  (match_arm_body (call callee: (identifier) @function.builtin))
  (annotated_declaration target: (call callee: (identifier) @function.builtin))
  (annotated_statement target: (call callee: (identifier) @function.builtin))
]
 (#eq? @function.builtin "assert"))

["{" "}"] @punctuation.bracket
(match_expression "if" @keyword.conditional "is" @operator)
(match_arm ["case" "if"] @keyword.conditional)
(match_arm ":" @punctuation.special)
(match_else_arm "else" @keyword.conditional ":" @punctuation.special)
[
  (else_clause "else" @keyword.conditional)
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
(region_statement name: (identifier) @label)
(binding "into" @keyword region: (identifier) @label)

(dependency_clause alias: (identifier) @module)
(dependency_selection name: (identifier) @variable)
(dependency_selection alias: (identifier) @variable)
[
  (dependency_clause "as" @keyword.import)
  (dependency_selection "as" @keyword.import)
]
[(invalid_dependency_name) (invalid_configuration_name)] @error

[
  (documentation "$doc" @keyword.directive)
  (todo_directive "$todo" @keyword.directive @comment.todo)
  (export_directive "$export" @keyword.directive)
  (configuration_directive) @keyword.directive
  (fast_math_directive) @keyword.directive
  (safe_math_directive) @keyword.directive
  (infallible_directive) @keyword.directive
  (unknown_source_directive) @keyword.directive
]
(export_route) @string.special.path
; The marker is invalid, not its authored operand or a sibling declaration.
(invalid_source_annotations [
  (documentation "$doc" @error)
  (todo_directive "$todo" @error)
  (export_directive "$export" @error)
  (configuration_directive) @error
  (fast_math_directive) @error
  (safe_math_directive) @error
  (infallible_directive) @error
  (unknown_source_directive) @error
])
(ERROR [
  (documentation "$doc" @error)
  (todo_directive "$todo" @error)
  (export_directive "$export" @error)
  (configuration_directive) @error
  (fast_math_directive) @error
  (safe_math_directive) @error
  (infallible_directive) @error
  (unknown_source_directive) @error
])
; Recovery can retain a target while rejecting part of the annotation operand.
[
  (annotated_declaration (documentation "$doc" @error (ERROR)))
  (annotated_declaration (todo_directive "$todo" @error (ERROR)))
  (annotated_statement (documentation "$doc" @error (ERROR)))
  (annotated_statement (todo_directive "$todo" @error (ERROR)))
]
