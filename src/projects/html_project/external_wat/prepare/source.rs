//! Retains authored comment and declaration sites and checks the pre-assembly text profile.
//!
//! Parenthesis depth determines adjacency and bounds text complexity. The `wast` AST,
//! not these sites, determines which declarations and instructions are present.

use super::{InvalidWatModuleCode, WatError, wat_error};
use std::ops::Range;
use wast::core::{
    Custom, Expression, FuncKind, FunctionType, ImportItems, InnerTypeKind, Instruction, ItemKind,
    ModuleField, TagType, Type, TypeUse,
};
use wast::lexer::{Lexer, TokenKind};
use wast::token::Span;

pub(super) const SIGNATURE_DIRECTIVE: &str = "@moth.sig";
pub(super) const MAX_ANNOTATION_BYTES: usize = 4 * 1024;
pub(super) const MAX_CONTROL_NESTING: usize = 100;
pub(super) const MAX_TYPE_ASSEMBLY_WORK: usize = 1_000_000;
const MAX_NESTING: usize = 100;
const BRANCH_HINT_SECTION: &str = "metadata.code.branch_hint";

pub(super) struct SourceSites {
    pub(super) module: Range<usize>,
    pub(super) fields: Vec<FieldSite>,
}

pub(super) struct FieldSite {
    pub(super) declaration: Range<usize>,
    pub(super) annotation: Option<Range<usize>>,
    pub(super) keyword: Option<usize>,
}

impl SourceSites {
    pub(super) fn scan(source: &str) -> Result<Self, WatError> {
        let mut module = 0..0;
        let mut fields = Vec::new();
        let mut pending_annotation = None;
        let mut field: Option<FieldSite> = None;
        let mut depth = 0;

        for token in Lexer::new(source).iter(0) {
            let token = token.map_err(|error| {
                text_error(
                    source,
                    InvalidWatModuleCode::InvalidText,
                    "WAT syntax error",
                    &error,
                )
            })?;
            let range = token.offset..token.offset + token.len as usize;
            match token.kind {
                TokenKind::Whitespace => continue,
                TokenKind::LineComment | TokenKind::BlockComment => {
                    let comment_end = if token.kind == TokenKind::BlockComment {
                        range.end - 2
                    } else {
                        range.end
                    };
                    let comment_start = range.start + 2;
                    let Some(annotation) = signature_range(source, comment_start..comment_end)
                    else {
                        continue;
                    };
                    if annotation.len() > MAX_ANNOTATION_BYTES {
                        return Err(wat_error(
                            InvalidWatModuleCode::ResourceLimit,
                            format!(
                                "A WAT signature annotation may contain at most {MAX_ANNOTATION_BYTES} bytes."
                            ),
                            annotation.start..annotation.start + SIGNATURE_DIRECTIVE.len(),
                            None,
                        ));
                    }
                    if module.is_empty() || depth != 1 {
                        return Err(dangling_annotation(annotation, None));
                    }
                    if let Some(previous) = pending_annotation.replace(annotation.clone()) {
                        return Err(wat_error(
                            InvalidWatModuleCode::InvalidAnnotation,
                            "A WAT declaration already has a signature annotation.",
                            annotation,
                            Some(previous),
                        ));
                    }
                    continue;
                }
                _ => {}
            }

            if depth == 0 {
                if !module.is_empty() || token.kind != TokenKind::LParen {
                    return Err(expected_module(range));
                }
                module.start = range.start;
                depth = 1;
                continue;
            }
            if module.is_empty() {
                if token.kind != TokenKind::Keyword || &source[range.clone()] != "module" {
                    return Err(expected_module(range));
                }
                module.end = range.end;
                continue;
            }

            if depth == 1
                && token.kind != TokenKind::LParen
                && let Some(annotation) = pending_annotation.take()
            {
                let following = (token.kind != TokenKind::RParen).then_some(range.clone());
                return Err(dangling_annotation(annotation, following));
            }
            if let Some(field) = &mut field {
                field.keyword.get_or_insert(range.start);
            }
            match token.kind {
                TokenKind::LParen => {
                    if depth == 1 {
                        field = Some(FieldSite {
                            keyword: None,
                            declaration: range.clone(),
                            annotation: pending_annotation.take(),
                        });
                    }
                    depth += 1;
                    if depth > MAX_NESTING {
                        return Err(wat_error(
                            InvalidWatModuleCode::ResourceLimit,
                            format!(
                                "A WAT module may nest at most {MAX_NESTING} parenthesised forms."
                            ),
                            range,
                            None,
                        ));
                    }
                }
                TokenKind::RParen => {
                    if depth == 2
                        && let Some(mut complete) = field.take()
                    {
                        complete.declaration.end = range.end;
                        fields.push(complete);
                    }
                    depth -= 1;
                }
                _ => {}
            }
        }

        if let Some(annotation) = pending_annotation {
            return Err(dangling_annotation(annotation, None));
        }
        if module.is_empty() {
            return Err(expected_module(source.len()..source.len()));
        }
        // The full WAT parser diagnoses unclosed forms or other malformed fields.
        Ok(Self { module, fields })
    }

    pub(super) fn field(&self, span: Span) -> Option<&FieldSite> {
        let key = Some(span.offset());
        let index = self
            .fields
            .binary_search_by_key(&key, |field| field.keyword)
            .ok()?;
        self.fields.get(index)
    }

    pub(super) fn declaration(&self, span: Span) -> Range<usize> {
        self.field(span)
            .map_or_else(|| self.module.clone(), |site| site.declaration.clone())
    }

    pub(super) fn containing_declaration(&self, span: Span) -> Range<usize> {
        let offset = span.offset();
        let after = self
            .fields
            .partition_point(|field| field.declaration.start <= offset);
        after
            .checked_sub(1)
            .and_then(|index| self.fields.get(index))
            .filter(|site| site.declaration.contains(&offset))
            .map_or_else(|| self.module.clone(), |site| site.declaration.clone())
    }
}

pub(super) fn require_profile(
    fields: &[ModuleField<'_>],
    sites: &SourceSites,
) -> Result<(), WatError> {
    let mut types = AssemblyTypes::default();
    for field in fields {
        let (span, facility) = match field {
            ModuleField::Func(function) => {
                types.include_inferred(&function.ty);
                if let FuncKind::Inline { expression, .. } = &function.kind {
                    require_expression_profile(expression, &mut types, function.span, sites)?;
                }
                continue;
            }
            ModuleField::Type(definition) => {
                types.include_definition(definition);
                continue;
            }
            ModuleField::Rec(group) => {
                // Even empty groups cost the encoder a step while walking the type list.
                types.entries += 1;
                for definition in &group.types {
                    types.include_definition(definition);
                }
                continue;
            }
            ModuleField::Import(import) => {
                let ImportItems::Single { sig, .. } = &import.items else {
                    return Err(wat_error(
                        InvalidWatModuleCode::UnsupportedProfile,
                        "The scalar WAT profile does not support compact imports.",
                        sites.declaration(import.span),
                        None,
                    ));
                };
                if let ItemKind::Func(signature)
                | ItemKind::FuncExact(signature)
                | ItemKind::Tag(TagType::Exception(signature)) = &sig.kind
                {
                    types.include_inferred(signature);
                }
                continue;
            }
            ModuleField::Custom(Custom::Raw(section)) if section.name == BRANCH_HINT_SECTION => {
                return Err(branch_hint_error(sites.declaration(section.span)));
            }
            ModuleField::Memory(memory) => (memory.span, "memories"),
            ModuleField::Table(table) => (table.span, "tables"),
            ModuleField::Global(global) => (global.span, "globals"),
            ModuleField::Tag(tag) => (tag.span, "exception tags"),
            ModuleField::Data(data) => (data.span, "data segments"),
            ModuleField::Elem(element) => (element.span, "element segments"),
            ModuleField::Start(index) => {
                // A `Start` AST field retains the reference span, not the field keyword.
                return Err(wat_error(
                    InvalidWatModuleCode::UnsupportedProfile,
                    "The scalar WAT profile does not support a start function.",
                    sites.containing_declaration(index.span()),
                    None,
                ));
            }
            _ => continue,
        };
        return Err(wat_error(
            InvalidWatModuleCode::UnsupportedProfile,
            format!("The scalar WAT profile does not support {facility}."),
            sites.declaration(span),
            None,
        ));
    }
    types.require_bounded_work(fields, sites)
}

/// Upper bound on the type entries and parameters that assembly can revisit.
#[derive(Default)]
struct AssemblyTypes {
    entries: usize,
    most_parameters: usize,
}

impl AssemblyTypes {
    fn include_definition(&mut self, definition: &Type<'_>) {
        self.entries += 1;
        if let InnerTypeKind::Func(signature) = &definition.def.kind {
            self.most_parameters = self.most_parameters.max(signature.params.len());
        }
    }

    fn include_inferred(&mut self, type_use: &TypeUse<'_, FunctionType<'_>>) {
        if type_use.index.is_none()
            && let Some(signature) = &type_use.inline
            && (!signature.params.is_empty() || !signature.results.is_empty())
        {
            self.entries += 1;
            self.most_parameters = self.most_parameters.max(signature.params.len());
        }
    }

    fn require_bounded_work(
        &self,
        fields: &[ModuleField<'_>],
        sites: &SourceSites,
    ) -> Result<(), WatError> {
        // For each defined function without an inline signature, wast may walk the
        // encoded type list to emit names. Resolving an explicit type can also register
        // each inherited parameter. Include the one possible inferred empty signature.
        let entries = self.entries + 1;
        let mut remaining = MAX_TYPE_ASSEMBLY_WORK;
        for field in fields {
            let ModuleField::Func(function) = field else {
                continue;
            };
            if !matches!(function.kind, FuncKind::Inline { .. }) || function.ty.inline.is_some() {
                continue;
            }
            let parameters = if function.ty.index.is_some() {
                self.most_parameters
            } else {
                0
            };
            let Some(next) = remaining.checked_sub(entries + parameters) else {
                return Err(wat_error(
                    InvalidWatModuleCode::ResourceLimit,
                    format!(
                        "WAT function type lookup work exceeds the limit of {MAX_TYPE_ASSEMBLY_WORK}. Supply inline parameter and result types to reduce this work."
                    ),
                    sites.declaration(function.span),
                    None,
                ));
            };
            remaining = next;
        }
        Ok(())
    }
}

fn require_expression_profile(
    expression: &Expression<'_>,
    types: &mut AssemblyTypes,
    span: Span,
    sites: &SourceSites,
) -> Result<(), WatError> {
    // These annotations become a custom section, which binary validation does not gate.
    // wast retains the hints but not their source spans, so label the owning function.
    if !expression.branch_hints.is_empty() {
        return Err(branch_hint_error(sites.declaration(span)));
    }

    // `wast` flattens folded and plain instructions into one stream. Match the resolver's
    // control stack to bound each named branch lookup, including in unsupported instructions
    // that the binary validator has not seen yet.
    let mut depth = 0usize;
    for instruction in expression.instrs.iter() {
        let block = match instruction {
            Instruction::block(block)
            | Instruction::loop_(block)
            | Instruction::if_(block)
            | Instruction::try_(block) => block,
            Instruction::try_table(table) => &table.block,
            Instruction::end(_) | Instruction::delegate(_) => {
                depth = depth.saturating_sub(1);
                continue;
            }
            Instruction::call_indirect(call) | Instruction::return_call_indirect(call) => {
                types.include_inferred(&call.ty);
                continue;
            }
            _ => continue,
        };

        depth += 1;
        if depth > MAX_CONTROL_NESTING {
            return Err(wat_error(
                InvalidWatModuleCode::ResourceLimit,
                format!("A WAT function may nest at most {MAX_CONTROL_NESTING} control blocks."),
                sites.declaration(span),
                None,
            ));
        }
        // Blocks with no parameters and at most one result encode their type directly.
        if let Some(signature) = &block.ty.inline
            && (!signature.params.is_empty() || signature.results.len() > 1)
        {
            types.include_inferred(&block.ty);
        }
    }
    Ok(())
}

fn branch_hint_error(primary: Range<usize>) -> WatError {
    wat_error(
        InvalidWatModuleCode::UnsupportedProfile,
        "The scalar WAT profile does not support branch hints.",
        primary,
        None,
    )
}

fn signature_range(source: &str, range: Range<usize>) -> Option<Range<usize>> {
    let comment = &source[range.clone()];
    let content = comment.trim_start();
    let payload = content.strip_prefix(SIGNATURE_DIRECTIVE)?;
    if !payload.is_empty() && !payload.starts_with(char::is_whitespace) {
        return None;
    }
    let start = range.start + comment.len() - content.len();
    Some(start..start + content.trim_end().len())
}

pub(super) fn expected_module(range: Range<usize>) -> WatError {
    wat_error(
        InvalidWatModuleCode::ExpectedCoreModule,
        "WAT syntax error: expected one core WAT module written as `(module ...)`.",
        range,
        None,
    )
}

pub(super) fn dangling_annotation(
    annotation: Range<usize>,
    declaration: Option<Range<usize>>,
) -> WatError {
    wat_error(
        InvalidWatModuleCode::InvalidAnnotation,
        "WAT signature annotation is not followed by a function declaration or function export in the same module.",
        annotation,
        declaration,
    )
}

pub(super) fn text_error(
    source: &str,
    reason: InvalidWatModuleCode,
    context: &str,
    error: &wast::Error,
) -> WatError {
    let start = source.floor_char_boundary(error.span().offset().min(source.len()));
    let end = Lexer::new(source)
        .iter(start)
        .next()
        .and_then(Result::ok)
        .map_or_else(
            || start + source[start..].chars().next().map_or(0, char::len_utf8),
            |token| start + token.len as usize,
        );
    wat_error(
        reason,
        format!("{context}: {}.", error.message()),
        start..end,
        None,
    )
}
