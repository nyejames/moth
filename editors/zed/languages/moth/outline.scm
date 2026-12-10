(function_definition
  signature: [
    (function_signature name: (identifier) @name)
    (method_signature name: (identifier) @name)
  ]) @item

(struct_declaration name: (identifier) @name) @item
(choice_declaration name: (identifier) @name) @item
(choice_variant name: (identifier) @name) @item
(trait_declaration name: (identifier) @name) @item
(trait_requirement name: (identifier) @name) @item
(type_alias name: (identifier) @name) @item

(source_file (binding name: (identifier) @name) @item)
(annotated_declaration target: (binding name: (identifier) @name) @item)
