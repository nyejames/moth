import { __moth_math_abs } from "@moth/scalar/math/abs.js";
import { __moth_math_overflow } from "@moth/scalar/math/overflow.js";

export function __moth_math_abs_i64(value) {
    "use strict";
    return value === -9223372036854775808n ? __moth_math_overflow() : __moth_math_abs(value);
}
