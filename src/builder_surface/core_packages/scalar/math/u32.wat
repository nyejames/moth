(module
  ;; @moth.sig min {left U32, right U32 -> U32}
  (func $min (export "min") (param $left i32) (param $right i32) (result i32)
    local.get $left
    local.get $right
    local.get $left
    local.get $right
    i32.lt_u
    select)

  ;; @moth.sig max {left U32, right U32 -> U32}
  (func $max (export "max") (param $left i32) (param $right i32) (result i32)
    local.get $left
    local.get $right
    local.get $left
    local.get $right
    i32.gt_u
    select)

  ;; @moth.sig clamp {value U32, lower U32, upper U32 -> U32}
  (func (export "clamp") (param $value i32) (param $lower i32) (param $upper i32) (result i32)
    local.get $value
    local.get $lower
    call $max
    local.get $upper
    call $min))
