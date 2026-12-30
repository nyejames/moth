(module
  ;; @moth.sig read_probe {offset I32 -> I32}
  (func (export "read-probe") (param i32) (result i32)
    local.get 0
    i32.const 1
    i32.add))
