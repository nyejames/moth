(module
  ;; @moth.sig min_i32 {left I32, right I32 -> I32}
  (func (export "signed-word-min") (param i32 i32) (result i32)
    local.get 0
    local.get 1
    local.get 0
    local.get 1
    i32.lt_s
    select)

  ;; @moth.sig min_u32 {left U32, right U32 -> U32}
  (func (export "unsigned-word-min") (param i32 i32) (result i32)
    local.get 0
    local.get 1
    local.get 0
    local.get 1
    i32.lt_u
    select)

  ;; @moth.sig min_i64 {left I64, right I64 -> I64}
  (func (export "signed-wide-min") (param i64 i64) (result i64)
    local.get 0
    local.get 1
    local.get 0
    local.get 1
    i64.lt_s
    select)

  ;; @moth.sig min_u64 {left U64, right U64 -> U64}
  (func (export "unsigned-wide-min") (param i64 i64) (result i64)
    local.get 0
    local.get 1
    local.get 0
    local.get 1
    i64.lt_u
    select)

  ;; @moth.sig negate_f32 {value F32 -> F32}
  (func (export "single-negate") (param f32) (result f32)
    local.get 0
    f32.neg)

  ;; @moth.sig negate_f64 {value F64 -> F64}
  (func (export "double-negate") (param f64) (result f64)
    local.get 0
    f64.neg)

  ;; @moth.sig f32_bits {value F32 -> I32}
  (func (export "single-bits") (param f32) (result i32)
    local.get 0
    i32.reinterpret_f32)

  ;; @moth.sig f64_bits {value F64 -> I64}
  (func (export "double-bits") (param f64) (result i64)
    local.get 0
    i64.reinterpret_f64))
