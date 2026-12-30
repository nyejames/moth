//! Closed implementation manifest for trusted scalar exports. These embedded files are
//! compiler inputs, not paths resolved against the user's project or the working directory.
//! A file implements a physical adapter, never a public declaration or constraint proof.

use crate::compiler_frontend::external_packages::ScalarJsAdapter;
use moth_lexical::numeric::fixed_scalar::FixedScalar;

/// The transitive sources participate in physical equality, not semantic instance identity.
/// Imports point to earlier files in the manifest, so demand can be emitted in one pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ScalarJsFile {
    pub(crate) module: &'static str,
    pub(crate) export: &'static str,
    pub(crate) arity: usize,
    pub(crate) source: &'static str,
    pub(crate) imports: &'static [&'static ScalarJsFile],
}

static OK: ScalarJsFile = ScalarJsFile {
    module: "@moth/scalar/ok.js",
    export: "__moth_scalar_ok",
    arity: 1,
    source: include_str!("scalar/ok.js"),
    imports: &[],
};
static SECOND: ScalarJsFile = ScalarJsFile {
    module: "@moth/scalar/second.js",
    export: "__moth_scalar_second",
    arity: 2,
    source: include_str!("scalar/second.js"),
    imports: &[],
};
static TRY_VALUE: ScalarJsFile = ScalarJsFile {
    module: "@moth/scalar/try_value.js",
    export: "__moth_scalar_try_value",
    arity: 3,
    source: include_str!("scalar/try_value.js"),
    imports: &[&OK],
};
static CHECKED_VALUE: ScalarJsFile = ScalarJsFile {
    module: "@moth/scalar/checked_value.js",
    export: "__moth_scalar_checked_value",
    arity: 3,
    source: include_str!("scalar/checked_value.js"),
    imports: &[&OK],
};

macro_rules! math_file {
    ($id:ident, $stem:literal, $arity:literal, [$($import:ident),*]) => {
        static $id: ScalarJsFile = ScalarJsFile {
            module: concat!("@moth/scalar/math/", $stem, ".js"),
            export: concat!("__moth_math_", $stem),
            arity: $arity,
            source: include_str!(concat!("scalar/math/", $stem, ".js")),
            imports: &[$(&$import),*],
        };
    };
}

math_file!(MIN, "min", 2, []);
math_file!(MAX, "max", 2, []);
math_file!(CLAMP, "clamp", 3, [MIN, MAX]);
math_file!(ABS, "abs", 1, [OK]);
math_file!(OVERFLOW, "overflow", 0, []);
math_file!(ABS_I8, "abs_i8", 1, [ABS, OVERFLOW]);
math_file!(ABS_I16, "abs_i16", 1, [ABS, OVERFLOW]);
math_file!(ABS_I32, "abs_i32", 1, [ABS, OVERFLOW]);
math_file!(ABS_I64, "abs_i64", 1, [ABS, OVERFLOW]);

pub(crate) fn overflow_file() -> &'static ScalarJsFile {
    &OVERFLOW
}

pub(crate) const FILES: &[&ScalarJsFile] = &[
    &OK,
    &SECOND,
    &TRY_VALUE,
    &CHECKED_VALUE,
    &MIN,
    &MAX,
    &CLAMP,
    &ABS,
    &OVERFLOW,
    &ABS_I8,
    &ABS_I16,
    &ABS_I32,
    &ABS_I64,
];

/// One file-backed implementation family per trusted declaration. The frontend
/// validates the linked parameter, error and retention contract before publication.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum NumericKernel {
    Min,
    Max,
    Clamp,
    Abs,
}

impl NumericKernel {
    pub(crate) fn parameter_count(self) -> usize {
        match self {
            Self::Min | Self::Max => 2,
            Self::Clamp => 3,
            Self::Abs => 1,
        }
    }

    pub(crate) fn js(self, fixed: Option<FixedScalar>) -> ScalarJsAdapter {
        match self {
            Self::Min => ScalarJsAdapter::Min,
            Self::Max => ScalarJsAdapter::Max,
            Self::Clamp => ScalarJsAdapter::Clamp,
            Self::Abs => match fixed {
                Some(FixedScalar::I8) => ScalarJsAdapter::AbsI8,
                Some(FixedScalar::I16) => ScalarJsAdapter::AbsI16,
                Some(FixedScalar::I32) => ScalarJsAdapter::AbsI32,
                Some(FixedScalar::I64) => ScalarJsAdapter::AbsI64,
                _ => ScalarJsAdapter::Abs,
            },
        }
    }
}

/// HTML's validated asset route is independent of direct Wasm lowering.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct ScalarWatAdapter {
    scalar: FixedScalar,
    kernel: NumericKernel,
}

impl ScalarWatAdapter {
    const PREFIX: &'static str = "__moth_math_wasm_";

    pub(crate) fn owns_runtime_helper(name: &str) -> bool {
        name.starts_with(Self::PREFIX)
    }

    pub(crate) fn new(kernel: NumericKernel, scalar: FixedScalar) -> Option<Self> {
        use FixedScalar::{F32, F64, I32, I64, U32, U64};
        (kernel != NumericKernel::Abs && matches!(scalar, I32 | U32 | I64 | U64 | F32 | F64))
            .then_some(Self { scalar, kernel })
    }

    pub(crate) fn scalar(self) -> FixedScalar {
        self.scalar
    }

    pub(crate) fn parameter_count(self) -> usize {
        self.kernel.parameter_count()
    }

    pub(crate) fn export(self) -> &'static str {
        match self.kernel {
            NumericKernel::Min => "min",
            NumericKernel::Max => "max",
            NumericKernel::Clamp => "clamp",
            NumericKernel::Abs => unreachable!("no registered Wasm error channel"),
        }
    }

    pub(crate) fn wrapper_name(self) -> String {
        format!("{}{}_{}", Self::PREFIX, self.export(), self.stem())
    }

    pub(crate) fn stem(self) -> &'static str {
        self.file().0
    }

    pub(crate) fn source(self) -> &'static str {
        self.file().1
    }

    fn file(self) -> (&'static str, &'static str) {
        match self.scalar {
            FixedScalar::I32 => ("i32", include_str!("scalar/math/i32.wat")),
            FixedScalar::U32 => ("u32", include_str!("scalar/math/u32.wat")),
            FixedScalar::I64 => ("i64", include_str!("scalar/math/i64.wat")),
            FixedScalar::U64 => ("u64", include_str!("scalar/math/u64.wat")),
            FixedScalar::F32 => ("f32", include_str!("scalar/math/f32.wat")),
            FixedScalar::F64 => ("f64", include_str!("scalar/math/f64.wat")),
            _ => unreachable!("unregistered scalar Wasm carrier"),
        }
    }
}

impl ScalarJsAdapter {
    pub(crate) const fn file(self) -> &'static ScalarJsFile {
        match self {
            Self::Second => &SECOND,
            Self::TryValue => &TRY_VALUE,
            Self::CheckedValue => &CHECKED_VALUE,
            Self::Min => &MIN,
            Self::Max => &MAX,
            Self::Clamp => &CLAMP,
            Self::Abs => &ABS,
            Self::AbsI8 => &ABS_I8,
            Self::AbsI16 => &ABS_I16,
            Self::AbsI32 => &ABS_I32,
            Self::AbsI64 => &ABS_I64,
        }
    }
}
