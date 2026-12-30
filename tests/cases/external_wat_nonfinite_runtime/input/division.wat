(module
  ;; @moth.sig ratio {numerator F64, denominator F64 -> F64}
  (func (export "divide") (param f64 f64) (result f64)
    local.get 0
    local.get 1
    f64.div))
