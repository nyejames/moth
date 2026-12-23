//! Data contracts for frontend-owned style directives.
//!
//! These types describe directive syntax, parser effects, formatter factories, and core
//! compiler-owned behavior. Frontend-owned directive values live in `builtins`.

use crate::compiler_frontend::ast::templates::template::Formatter;
use crate::compiler_frontend::execution_constraints::RequiredConstraints;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::style_directives::compatibility::TemplateHeadCompatibility;
use crate::compiler_frontend::tokenizer::tokens::TemplateBodyMode;

/// The `$doc` source directive name.
///
/// Both the registry and AST metadata owners read the name from here so recognition and
/// diagnostic wording cannot drift apart.
pub(crate) const DOC_DIRECTIVE_NAME: &str = "doc";

/// The `$todo` source directive name.
///
/// Both the registry and AST validation owners read the name from here so recognition and
/// diagnostic wording cannot drift apart.
pub(crate) const TODO_DIRECTIVE_NAME: &str = "todo";
pub(crate) const REGION_DIRECTIVE_NAME: &str = "region";
pub(crate) const RUNTIME_DIRECTIVE_NAME: &str = "runtime";

/// The `$export` directive name.
///
/// It is a source modifier, so the header walk reads the name from here to keep recognition and
/// file-role checks aligned.
pub(crate) const EXPORT_DIRECTIVE_NAME: &str = "export";

/// The `$config` directive name.
///
/// It is a source modifier, so the template-head parser and the header walk both read the name
/// from here to keep their context checks aligned.
pub(crate) const CONFIG_DIRECTIVE_NAME: &str = "config";

/// The `$fast_math` source-directive name.
///
/// It selects fast semantics for fixed-integer and binary-float arithmetic in its lexical scope.
pub(crate) const FAST_MATH_DIRECTIVE_NAME: &str = "fast_math";

/// Which source position owns a directive name.
///
/// WHAT:
/// - `TemplateHead` prefixes a template and modifies that template.
/// - `Source` is every other position, including the inside of a code template body.
///
/// WHY:
/// - An unknown directive token and the names that could appear in its place depend on the
///   position, so the tokenizer needs the occurrence to choose accurate diagnostic wording.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DirectiveOccurrence {
    TemplateHead,
    Source,
}

/// Semantic role of one recognised source directive.
///
/// Attachment handles every directive in one run, then each kind applies its own meaning
/// without re-resolving names or branching on spelling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceDirectiveKind {
    Config,
    Export,
    Doc,
    Todo,
    Region,
    Runtime,
    FastMath,
}

/// Non-inherited role of the immediately following statement. A region label is not
/// an expression or a numeric constraint and must never propagate to nested statements.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StatementRole {
    Ordinary,
    Region {
        name: crate::compiler_frontend::symbols::string_interning::StringId,
        span: SourceSpan,
    },
    RuntimeFragment,
}

/// Attachment of one complete run to the following statement.
///
/// WHAT: whether the run selects fast numeric semantics, the constraints it requires and the
///       target statement's first authored token.
/// WHY: the mode is lexical while a required constraint is one verification boundary, so the
///      statement parser applies each separately without re-reading the run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StatementSourceAttachment {
    pub(crate) role: StatementRole,
    pub(crate) fast_math: bool,
    pub(crate) required: RequiredConstraints,
    pub(crate) target_span: SourceSpan,
}

/// Operand shape a source directive requires after its name.
///
/// WHAT: `None` accepts no operand; `RequiredSingleString` requires exactly one compile-time
///       String expression whose tokens the AST owner parses and folds; `OptionalPublicRoute`
///       accepts at most one authored path spelling the facade-relative public suffix.
/// WHY: the header and statement attachment owners read one contract per directive instead of
///      hard-coding operand acceptance by directive name, and `$export` keeps its optional
///      operand distinct from the expression operands `$doc` and `$todo` fold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceModifierOperand {
    None,
    RequiredSingleString,
    RequiredLabel,
    OptionalPublicRoute,
}

/// Core language directive behavior handled directly by compiler-owned template parsing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoreStyleDirectiveKind {
    Note,
    Raw,
}

/// Supported optional single-operand types for handler-based directives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StyleDirectiveArgumentType {
    String,
}

/// Parsed value for an optional handler-based style operand.
#[derive(Clone, Debug)]
pub enum StyleDirectiveArgumentValue {
    String(String),
}

/// Formatter factory used by handler-based directives.
///
/// Returns:
/// - `Ok(formatter)` to set/replace the active formatter.
/// - `Err(message)` for user-facing directive operand/configuration errors.
pub type FormatterFactory = fn(Option<&StyleDirectiveArgumentValue>) -> Result<Formatter, String>;

/// Full behavior contract for one handler-based style directive.
///
/// WHAT:
/// - Carries optional operand typing, style-state effects, and formatter factory behavior.
///
/// WHY:
/// - Frontend-owned formatter built-ins share one contract so parser dispatch stays generic.
#[derive(Clone, Debug)]
pub struct StyleDirectiveHandlerSpec {
    /// Optional single operand contract for `$name value`.
    pub argument_type: Option<StyleDirectiveArgumentType>,
    /// Semantic label written to `Style::id`, separate from the formatter callback.
    pub style_id: &'static str,
    /// Whether to treat child-template delimiters as literal text.
    pub suppress_child_templates: bool,
    /// Formatter factory invoked with the parsed optional operand.
    pub formatter_factory: FormatterFactory,
}

/// Directive class contract.
#[derive(Clone, Debug)]
pub enum StyleDirectiveKind {
    Core(CoreStyleDirectiveKind),
    Handler(StyleDirectiveHandlerSpec),
    /// A source-only directive with its semantic kind and operand shape.
    SourceModifier {
        kind: SourceDirectiveKind,
        operand: SourceModifierOperand,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemplateOutputRequirement {
    Any,
    Character,
}

/// Frontend-owned contract for one style directive.
///
/// `body_mode` selects template-body tokenization when this directive owns that choice.
/// `head_compatibility` controls compatibility with other head items and `kind` controls
/// occurrence eligibility and AST-level handling.
#[derive(Clone, Debug)]
pub struct StyleDirectiveSpec {
    pub name: String,
    pub body_mode: Option<TemplateBodyMode>,
    pub head_compatibility: TemplateHeadCompatibility,
    pub output_requirement: TemplateOutputRequirement,
    pub kind: StyleDirectiveKind,
}

impl StyleDirectiveSpec {
    /// Declare a handler-based frontend directive.
    pub fn handler(
        name: impl Into<String>,
        body_mode: Option<TemplateBodyMode>,
        head_compatibility: TemplateHeadCompatibility,
        handler: StyleDirectiveHandlerSpec,
    ) -> Self {
        Self {
            name: name.into(),
            body_mode,
            head_compatibility,
            output_requirement: TemplateOutputRequirement::Character,
            kind: StyleDirectiveKind::Handler(handler),
        }
    }

    /// Internal helper for compiler-owned core template directives.
    pub(crate) fn core(
        name: &str,
        body_mode: Option<TemplateBodyMode>,
        head_compatibility: TemplateHeadCompatibility,
        kind: CoreStyleDirectiveKind,
        output_requirement: TemplateOutputRequirement,
    ) -> Self {
        Self {
            name: name.to_string(),
            body_mode,
            head_compatibility,
            output_requirement,
            kind: StyleDirectiveKind::Core(kind),
        }
    }

    /// Internal helper for source-directive names.
    pub(crate) fn source_modifier(
        name: &str,
        kind: SourceDirectiveKind,
        operand: SourceModifierOperand,
    ) -> Self {
        Self {
            name: name.to_string(),
            body_mode: None,
            head_compatibility: TemplateHeadCompatibility::default(),
            output_requirement: TemplateOutputRequirement::Any,
            kind: StyleDirectiveKind::SourceModifier { kind, operand },
        }
    }
}
