import { __moth_math_min } from "@moth/scalar/math/min.js";
import { __moth_math_max } from "@moth/scalar/math/max.js";

export function __moth_math_clamp(value, lower, upper) {
    "use strict";
    return __moth_math_min(__moth_math_max(value, lower), upper);
}
