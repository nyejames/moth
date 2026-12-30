(module
  (func (export "spare") (result i32)
    i32.const 1)

  ;; Réserve: an annotation never describes a preceding function.
  ;; @moth.sig spare_score {-> I32}
)
