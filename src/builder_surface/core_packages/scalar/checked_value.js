import { __moth_scalar_ok } from "@moth/scalar/ok.js";

export function __moth_scalar_checked_value(ok, code, value) {
    "use strict";
    if (ok) return __moth_scalar_ok(value);
    return { tag: "err", value: { __MOTH_MESSAGE_FIELD__: "unavailable", __MOTH_CODE_FIELD__: code >>> 0 } };
}
