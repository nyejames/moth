(module
  ;; @moth.sig min {left I32, right I32 -> I32}
  (func $min (export "min") (param $left i32) (param $right i32) (result i32)
    local.get $left
    local.get $right
    local.get $left
    local.get $right
    i32.lt_s
    select)

  ;; @moth.sig max {left I32, right I32 -> I32}
  (func $max (export "max") (param $left i32) (param $right i32) (result i32)
    local.get $left
    local.get $right
    local.get $left
    local.get $right
    i32.gt_s
    select)

  ;; @moth.sig clamp {value I32, lower I32, upper I32 -> I32}
  (func (export "clamp") (param $value i32) (param $lower i32) (param $upper i32) (result i32)
    local.get $value
    local.get $lower
    call $max
    local.get $upper
    call $min))
