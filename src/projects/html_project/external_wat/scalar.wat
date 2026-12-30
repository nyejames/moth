(module
  ;; @moth.sig min_i32 {left I32, right I32 -> I32}
  (func (export "min_i32") (param $left i32) (param $right i32) (result i32)
    local.get $left
    local.get $right
    local.get $left
    local.get $right
    i32.lt_s
    select))
