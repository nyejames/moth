(module
  (import "@moth/scalar" "min_i32" (func $min (param i32 i32) (result i32)))

  ;; @moth.sig reserve_score {value I32 -> I32}
  (func (export "reserve") (param i32) (result i32)
    local.get 0
    i32.const 9
    call $min))
