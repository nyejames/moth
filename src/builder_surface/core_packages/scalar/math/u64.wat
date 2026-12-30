(module
  ;; @moth.sig min {left U64, right U64 -> U64}
  (func $min (export "min") (param $left i64) (param $right i64) (result i64)
    local.get $left
    local.get $right
    local.get $left
    local.get $right
    i64.lt_u
    select)

  ;; @moth.sig max {left U64, right U64 -> U64}
  (func $max (export "max") (param $left i64) (param $right i64) (result i64)
    local.get $left
    local.get $right
    local.get $left
    local.get $right
    i64.gt_u
    select)

  ;; @moth.sig clamp {value U64, lower U64, upper U64 -> U64}
  (func (export "clamp") (param $value i64) (param $lower i64) (param $upper i64) (result i64)
    local.get $value
    local.get $lower
    call $max
    local.get $upper
    call $min))
