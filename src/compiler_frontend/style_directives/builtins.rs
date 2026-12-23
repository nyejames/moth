//! Frontend-owned style directive definitions.
//!
//! The order in this file is intentionally stable because diagnostic rendering lists supported
//! directives in registry order.

use crate::compiler_frontend::ast::templates::styles::code::code_formatter_factory;
use crate::compiler_frontend::ast::templates::styles::css::css_formatter_factory;
use crate::compiler_frontend::ast::templates::styles::escape_html::escape_html_formatter_factory;
use crate::compiler_frontend::ast::templates::styles::html::html_formatter_factory;
use crate::compiler_frontend::ast::templates::styles::markdown::markdown_formatter_factory;
use crate::compiler_frontend::style_directives::TemplateHeadConflictReason;
use crate::compiler_frontend::style_directives::compatibility::{
    TemplateHeadCompatibility, TemplateHeadTag,
};
use crate::compiler_frontend::style_directives::specs::{
    CONFIG_DIRECTIVE_NAME, EXPORT_DIRECTIVE_NAME, FAST_MATH_DIRECTIVE_NAME, REGION_DIRECTIVE_NAME,
    RUNTIME_DIRECTIVE_NAME, SourceDirectiveKind, SourceModifierOperand, StyleDirectiveArgumentType,
    StyleDirectiveHandlerSpec, StyleDirectiveKind, StyleDirectiveSpec,
};
use crate::compiler_frontend::tokenizer::tokens::TemplateBodyMode;

pub(crate) fn frontend_built_in_directives() -> Vec<StyleDirectiveSpec> {
    let formatter_compatibility = TemplateHeadCompatibility::blocks_same(
        TemplateHeadTag::FORMATTER_DIRECTIVE,
        TemplateHeadConflictReason::MultipleFormatters,
    );

    vec![
        StyleDirectiveSpec {
            name: "raw".to_owned(),
            body_mode: Some(TemplateBodyMode::Normal),
            head_compatibility: formatter_compatibility,
            kind: StyleDirectiveKind::Raw,
        },
        StyleDirectiveSpec::handler(
            "md",
            Some(TemplateBodyMode::Normal),
            formatter_compatibility,
            StyleDirectiveHandlerSpec {
                argument_type: None,
                style_id: "markdown",
                suppress_child_templates: false,
                formatter_factory: markdown_formatter_factory,
            },
        ),
        StyleDirectiveSpec::handler(
            "html",
            Some(TemplateBodyMode::Normal),
            formatter_compatibility,
            StyleDirectiveHandlerSpec {
                argument_type: None,
                style_id: "html",
                suppress_child_templates: false,
                formatter_factory: html_formatter_factory,
            },
        ),
        StyleDirectiveSpec::handler(
            "css",
            Some(TemplateBodyMode::Balanced),
            formatter_compatibility,
            StyleDirectiveHandlerSpec {
                argument_type: Some(StyleDirectiveArgumentType::String),
                style_id: "css",
                suppress_child_templates: false,
                formatter_factory: css_formatter_factory,
            },
        ),
        StyleDirectiveSpec::handler(
            "escape_html",
            Some(TemplateBodyMode::Normal),
            formatter_compatibility,
            StyleDirectiveHandlerSpec {
                argument_type: None,
                style_id: "escape_html",
                suppress_child_templates: false,
                formatter_factory: escape_html_formatter_factory,
            },
        ),
        StyleDirectiveSpec::handler(
            "code",
            Some(TemplateBodyMode::Balanced),
            formatter_compatibility,
            StyleDirectiveHandlerSpec {
                argument_type: Some(StyleDirectiveArgumentType::String),
                style_id: "code",
                suppress_child_templates: true,
                formatter_factory: code_formatter_factory,
            },
        ),
        StyleDirectiveSpec::source_modifier(
            EXPORT_DIRECTIVE_NAME,
            SourceDirectiveKind::Export,
            SourceModifierOperand::OptionalPublicRoute,
        ),
        StyleDirectiveSpec::source_modifier(
            CONFIG_DIRECTIVE_NAME,
            SourceDirectiveKind::Config,
            SourceModifierOperand::None,
        ),
        StyleDirectiveSpec::source_modifier(
            REGION_DIRECTIVE_NAME,
            SourceDirectiveKind::Region,
            SourceModifierOperand::RequiredLabel,
        ),
        StyleDirectiveSpec::source_modifier(
            RUNTIME_DIRECTIVE_NAME,
            SourceDirectiveKind::Runtime,
            SourceModifierOperand::None,
        ),
        StyleDirectiveSpec::source_modifier(
            FAST_MATH_DIRECTIVE_NAME,
            SourceDirectiveKind::FastMath,
            SourceModifierOperand::None,
        ),
    ]
}
