//! Parser-owned data model for a parsed JavaScript binding module.
//!
//! WHAT: defines the structures that the `@moth.*` annotation parser produces before
//!       any conversion into compiler frontend types such as `ExternalFunctionDef`.
//! WHY: keeps the JS scanner independent of compiler frontend structures, sharing only the
//!      compiler-owned directive and declaration enums its diagnostics carry.

use crate::compiler_frontend::compiler_messages::{
    ExternalJsAnnotationDirective, ExternalJsDeclarationKind, NamingConvention,
};
use moth_lexical::numeric::fixed_scalar::FixedScalarValue;

/// A byte range inside a JS file.
///
/// Parser-owned spans retain only byte offsets. The provider mints exact
/// `SourceSpan`s in the provider-owned source record, so diagnostics point at the
/// authored JavaScript range without a separate line fact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsSourceSpan {
    pub byte_start: usize,
    pub byte_end: usize,
}

impl JsSourceSpan {
    /// Creates a zero-width span at the given byte position.
    pub fn at(byte: usize) -> Self {
        Self {
            byte_start: byte,
            byte_end: byte,
        }
    }

    /// Creates a span covering a byte range.
    pub fn range(byte_start: usize, byte_end: usize) -> Self {
        Self {
            byte_start,
            byte_end,
        }
    }
}

/// The JavaScript declaration form a scanner records for binding.
///
/// `BlockArrow` is the parenthesised block-bodied arrow form the builder supports. A
/// `LiteralConstant` starts with an unsigned decimal digit and is the only initialiser form
/// `@moth.const` can describe. Every other initialiser shape is unsupported and is reported with
/// the unsupported-form wording rather than a missing-export correction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsDeclarationKind {
    Function,
    BlockArrow,
    LiteralConstant,
    UnsupportedInitializer,
}

/// Classification for parser-local diagnostics.
///
/// WHAT: each variant maps to a specific user-facing error or warning produced by
///       the JS annotation scanner.
/// WHY: structured kinds let the provider layer convert these into stable
///      diagnostic-family codes later.
///
/// Typed annotation-binding kinds carry no prose: their `message` is empty and the provider
/// renders the user-facing text from these facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsDiagnosticKind {
    UnsupportedPackageTag,
    UnknownMothDirective,
    UnannotatedExport,
    /// An annotation binds to the nearest supported declaration, which lacks `export`.
    MissingExportKeyword {
        directive: ExternalJsAnnotationDirective,
        declaration: ExternalJsDeclarationKind,
        moth_name: String,
        js_name: String,
        /// The declaration keyword through its name, where `export` belongs.
        declaration_span: JsSourceSpan,
    },
    /// No supported declaration directly follows an annotation.
    OrphanedAnnotation {
        directive: ExternalJsAnnotationDirective,
        moth_name: String,
    },
    AnnotationExportKindMismatch,
    InvalidConstant,
    InvalidMothName {
        name: String,
        expected: NamingConvention,
    },
    ReservedMothName {
        name: String,
    },
    DuplicateMothName,
    DuplicateJsExportName,
    DefaultExport,
    /// A local export-list declaration, which is syntax-only rather than module loading.
    ReExport,
    /// An export-list or star re-export that loads another module.
    ReExportFrom,
    /// A CommonJS export assignment, not a module-loading operation.
    CommonJsExport,
    /// A CommonJS `require()` call, which loads another module.
    CommonJsRequire,
    ClassExport,
    ArbitraryImport,
    DynamicImport,
    UnsupportedParameterPattern,
    UnsupportedTypeSyntax,
    GenericExternalFunction,
    GenericExternalType,
    VoidReturn,
    MultiSuccessReturn,
    /// An explicit `-> !` return clause was followed by a success, error or other return
    /// syntax instead of being the whole contract.
    MixedNeverReturnContract,
    UnknownExternalType,
    ArityMismatch,
    InvalidReceiverParameter,
    UnsupportedRuntimeImportForm,
    UnknownRuntimeImportName,
    ExpressionBodiedArrowExport,
}

/// A diagnostic emitted by the JS parser before conversion to compiler diagnostics.
///
/// WHAT: carries the offending span, a structured kind and a message that is empty for the
///       typed annotation-binding kinds the provider renders from facts.
/// WHY: the provider layer can transform these into stable diagnostic-family codes while
///      the parser itself stays independent of diagnostic draft construction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsParserDiagnostic {
    pub message: String,
    pub span: JsSourceSpan,
    pub kind: JsDiagnosticKind,
}

/// A single parameter parsed from a `@moth.sig` signature.
///
/// WHAT: describes one Moth-facing parameter. Receiver-shaped signatures are still
///       classified when the first parameter is named `this` so registration boundaries
///       can reject them with a targeted diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedParameter {
    pub name: String,
    pub type_name: String,
    pub is_receiver: bool,
    pub is_mutable: bool,
}

/// A single success return type parsed from a `@moth.sig` signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedReturnType {
    pub type_name: String,
}

/// The parsed return clause of one `@moth.sig` signature.
///
/// WHAT: states whether the annotation declares ordinary success/error returns or the whole
///       `-> !` contract.
/// WHY: a Never binding has no success slot and no error slot. Keeping it in the enum makes a
///      malformed mixed signature unrepresentable after parsing, so registration cannot read
///      Never as an ordinary void success or invent a defensive invariant check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedReturnClause {
    /// Ordinary success returns and the optional final error return.
    Returns {
        returns: Vec<ParsedReturnType>,
        has_error_return: bool,
    },
    /// The explicit whole-contract `-> !`.
    Never,
}

impl Default for ParsedReturnClause {
    fn default() -> Self {
        Self::Returns {
            returns: Vec::new(),
            has_error_return: false,
        }
    }
}

/// The parsed head of a `@moth.sig` annotation.
///
/// WHAT: represents the Moth-facing parameter list and return clause after
///       light-weight signature parsing.
/// WHY: the provider layer will validate type names against known builtins and
///      `@moth.opaque` declarations and then construct `ExternalFunctionDef` values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSignature {
    pub parameters: Vec<ParsedParameter>,
    pub return_clause: ParsedReturnClause,
    /// Parser-local recovery flag for rejected generic-looking `@moth.sig`
    /// preambles. This is not external package metadata; provider registration
    /// stops before converting a module with parser diagnostics.
    pub has_unsupported_generic_parameters: bool,
}

impl ParsedSignature {
    /// Returns the number of ABI parameters, counting the receiver `this` as one.
    pub fn abi_parameter_count(&self) -> usize {
        self.parameters.len()
    }

    /// Returns true if the first parameter is a receiver (`this`).
    pub fn has_receiver(&self) -> bool {
        self.parameters.first().is_some_and(|p| p.is_receiver)
    }
}

/// A function or method discovered in a JS file and matched to a `@moth.sig` annotation.
///
/// WHAT: binds the Moth-facing name (from `@moth.sig`) to the JS export name
///       and the parsed signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedJsFunction {
    pub moth_name: String,
    pub js_name: String,
    pub signature: ParsedSignature,
    pub annotation_span: JsSourceSpan,
    pub export_span: JsSourceSpan,
}

/// A literal-backed export matched to `@moth.const`.
///
/// The numeric owner has already materialised the value. Its carrier owns both the fixed scalar
/// identity and exact payload, so registration never reparses or narrows the authored literal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedJsConstant {
    pub moth_name: String,
    pub js_name: String,
    pub value: FixedScalarValue,
    pub annotation_span: JsSourceSpan,
    pub export_span: JsSourceSpan,
    pub literal_span: JsSourceSpan,
}

/// An opaque external type declared with `@moth.opaque`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedOpaqueType {
    pub name: String,
    pub span: JsSourceSpan,
}

/// A single registered runtime module import discovered in a JS source file.
///
/// WHAT: records that the JS file imports specific symbols from a registered core
///       runtime module such as `@moth/runtime`.
/// WHY: provider and backend emission need actual parsed imports, not fallibility
///      inference, to decide which runtime modules to emit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedRuntimeImport {
    pub module_name: String,
    pub imported_names: Vec<String>,
    pub span: JsSourceSpan,
}

/// Final result of parsing one JS source file.
///
/// WHAT: collects opaque types, callable signatures, literal constants, registered runtime imports
///       and diagnostics produced while scanning and binding.
/// WHY: this is the complete parser output consumed by the JS import provider and
///      built-in JS-backed package registration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedJsModule {
    pub opaque_types: Vec<ParsedOpaqueType>,
    pub free_functions: Vec<ParsedJsFunction>,
    pub receiver_methods: Vec<ParsedJsFunction>,
    pub constants: Vec<ParsedJsConstant>,
    pub runtime_imports: Vec<ParsedRuntimeImport>,
    pub diagnostics: Vec<JsParserDiagnostic>,
}

impl ParsedJsModule {
    /// Creates an empty parsed module with no symbols and no diagnostics.
    pub fn empty() -> Self {
        Self {
            opaque_types: Vec::new(),
            free_functions: Vec::new(),
            receiver_methods: Vec::new(),
            constants: Vec::new(),
            runtime_imports: Vec::new(),
            diagnostics: Vec::new(),
        }
    }
}
