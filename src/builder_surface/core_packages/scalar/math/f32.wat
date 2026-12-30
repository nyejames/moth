(module
  ;; @moth.sig min {left F32, right F32 -> F32}
  (func (export "min") (param $left f32) (param $right f32) (result f32)
    local.get $left
    local.get $right
    f32.min)

  ;; @moth.sig max {left F32, right F32 -> F32}
  (func (export "max") (param $left f32) (param $right f32) (result f32)
    local.get $left
    local.get $right
    f32.max)

  ;; @moth.sig clamp {value F32, lower F32, upper F32 -> F32}
  (func (export "clamp") (param $value f32) (param $lower f32) (param $upper f32) (result f32)
    local.get $value
    local.get $lower
    f32.max
    local.get $upper
    f32.min))
