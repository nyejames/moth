(module
  ;; @moth.sig min {left F64, right F64 -> F64}
  (func (export "min") (param $left f64) (param $right f64) (result f64)
    local.get $left
    local.get $right
    f64.min)

  ;; @moth.sig max {left F64, right F64 -> F64}
  (func (export "max") (param $left f64) (param $right f64) (result f64)
    local.get $left
    local.get $right
    f64.max)

  ;; @moth.sig clamp {value F64, lower F64, upper F64 -> F64}
  (func (export "clamp") (param $value f64) (param $lower f64) (param $upper f64) (result f64)
    local.get $value
    local.get $lower
    f64.max
    local.get $upper
    f64.min))
