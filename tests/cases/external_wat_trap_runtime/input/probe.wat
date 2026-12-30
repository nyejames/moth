(module
  ;; @moth.sig check_status {status I32}
  (func (export "check-status") (param i32)
    local.get 0
    if
      unreachable
    end))
