(module
  ;; @moth.sig min {left I64, right I64 -> I64}
  (func $min (export "min") (param $left i64) (param $right i64) (result i64)
    local.get $left
    local.get $right
    local.get $left
    local.get $right
    i64.lt_s
    select)

  ;; @moth.sig max {left I64, right I64 -> I64}
  (func $max (export "max") (param $left i64) (param $right i64) (result i64)
    local.get $left
    local.get $right
    local.get $left
    local.get $right
    i64.gt_s
    select)

  ;; @moth.sig clamp {value I64, lower I64, upper I64 -> I64}
  (func (export "clamp") (param $value i64) (param $lower i64) (param $upper i64) (result i64)
    local.get $value
    local.get $lower
    call $max
    local.get $upper
    call $min))
