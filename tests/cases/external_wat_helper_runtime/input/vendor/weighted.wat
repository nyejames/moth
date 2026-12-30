(module
  (type $pair (func (param i32 i32) (result i32)))
  (import "@moth/scalar" "min_i32" (func $min (type $pair)))

  (func $calculate (type $pair)
    local.get 0
    local.get 1
    call $min
    i32.const 10
    i32.mul
    local.get 0
    i32.add)

  ;; @moth.sig weighted_score {left I32, right I32 -> I32}
  ;; The function import occupies index 0.
  (export "weighted\22score" (func 1)))
