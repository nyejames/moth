import { __moth_scalar_ok } from "@moth/scalar/ok.js";

export function __moth_math_abs(value) {
    "use strict";
    return __moth_scalar_ok(value < 0 ? -value : value);
}
