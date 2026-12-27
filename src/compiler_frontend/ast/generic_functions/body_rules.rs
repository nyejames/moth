//! Template-aware generic function body validation.
//!
//! WHAT: parses generic function bodies against their unresolved generic parameter `TypeId`s
//! without emitting executable AST/HIR nodes.
//! WHY: a generic body may depend only on guarantees of its declared limits. Imported callers
//! use the selected symbolic dependencies, not the provider's dormant body.

use crate::compiler_frontend::ast::ast_nodes::{AstFunctionIdentity, AstNode, NodeKind};
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::expressions::failure_classification::{
    AstBuiltinFailureSummaries, SelectedSourceCall,
};
use crate::compiler_frontend::ast::function_body_to_ast;
use crate::compiler_frontend::ast::generic_functions::GenericFunctionTemplate;
use crate::compiler_frontend::ast::generic_functions::construction_facts::{
    GenericConstructionContext, GenericConstructionFacts,
};
use crate::compiler_frontend::ast::module_ast::scope_context::ScopeContext;
use crate::compiler_frontend::ast::receiver_methods::TemplateCall;
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::ast::{AstConstraintBoundary, AstConstraintStatementSpan};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::constraints;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{DiagnosticBag, DiagnosticDraft};
use crate::compiler_frontend::execution_constraints::{ConstraintSet, ExecutionConstraint};
use crate::compiler_frontend::public_interface::{
    PublicSymbolicGuaranteeDependency, PublicSymbolicGuaranteeSite, PublicSymbolicGuaranteeWitness,
};
use crate::compiler_frontend::semantic_identity::StablePackageIdentity;
use crate::compiler_frontend::source::{
    FrozenIdentityHandle, LocalSpan, SourceId, SourceSpan, inline_span_within,
};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::traits::definitions::ResolvedTraitRequirement;
use crate::compiler_frontend::traits::environment::TraitEnvironment;
use crate::compiler_frontend::traits::ids::{TraitId, TraitRequirementId};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

/// Generic body validation executes the ordinary body parser and retains its two-lane failure.
/// A corrupted frozen token table is an internal compiler failure even while validating a source
/// generic template.
type GenericFunctionBodyValidationResult<T> = Result<T, ExpressionParseError>;

/// Input bundle for generic body validation.
///
/// WHAT: keeps the mutable parser services together while the caller owns construction of the
/// stage-appropriate `ScopeContext`.
/// WHY: AST emission already knows file visibility, expected returns, and local parameters;
/// this validator should only own the generic-template body rule itself.
pub(crate) struct GenericFunctionBodyValidationInput<'a, 'environment> {
    pub(crate) template: &'a GenericFunctionTemplate,
    pub(crate) context: ScopeContext,
    pub(crate) type_interner: &'a mut AstTypeInterner<'environment>,
    pub(crate) expression_builder: &'a mut AstExpressionBuilder,
    pub(crate) const_values: &'a mut ConstValueStore,
    pub(crate) warnings: &'a mut DiagnosticBag,
    pub(crate) string_table: &'a mut StringTable,
    pub(crate) path_fork: &'a mut PathInternerFork,
}

/// Parses and retains a generic function template body for final frontend validation.
///
/// Static selection and terminality consume the retained typed AST before it is discarded.
/// Concrete instance emission still reparses the immutable template after call-site inference
/// succeeds because unresolved generic parameter types cannot enter executable HIR.
pub(crate) fn validate_generic_function_body(
    input: GenericFunctionBodyValidationInput<'_, '_>,
) -> GenericFunctionBodyValidationResult<Vec<AstNode>> {
    let GenericFunctionBodyValidationInput {
        template,
        mut context,
        type_interner,
        expression_builder,
        const_values,
        warnings,
        string_table,
        path_fork,
    } = input;

    context.generic_template_validation = true;

    let Some(body) = template.body_tokens.as_ref() else {
        return Err(ExpressionParseError::Infrastructure(
            crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "declaring-module generic validation requires retained body syntax",
            )
            .into(),
        ));
    };
    let construction_facts = Rc::new(RefCell::new(GenericConstructionFacts::default()));
    context.generic_construction = Some(GenericConstructionContext::Record {
        facts: Rc::clone(&construction_facts),
        parameters: template.generic_parameter_list_id,
    });
    let parse_owner = body.parse_owner();
    let (mut body_cursor, _) = parse_owner.cursor()?;
    // The validation context is built as an independent root by the caller, so its body must
    let parsed_body = function_body_to_ast(
        &mut body_cursor,
        context,
        None,
        type_interner,
        expression_builder,
        const_values,
        warnings,
        string_table,
        path_fork,
    );
    let nodes = parsed_body?.expect_complete_nodes("a generic function template body")?;
    body.record_construction_facts(std::mem::take(&mut *construction_facts.borrow_mut()));
    Ok(nodes)
}

#[derive(Default)]
pub(crate) struct GenericTemplateClosures {
    pub(crate) authored: FxHashSet<PathId>,
    pub(crate) selected: FxHashSet<PathId>,
}

/// Dormant templates own all their authored checks, but symbolic guarantees depend only
/// on closures that the selected body can form.
pub(crate) fn generic_template_closures(
    bodies: &[AstNode],
    closures: &FxHashSet<PathId>,
    summaries: &AstBuiltinFailureSummaries,
) -> GenericTemplateClosures {
    let mut pending: Vec<_> = bodies
        .iter()
        .filter_map(AstNode::function_identity)
        .filter(|identity| {
            !matches!(identity, AstFunctionIdentity::Authored(path) if closures.contains(path))
        })
        .map(|identity| (identity, true))
        .collect();
    let mut formed = GenericTemplateClosures::default();
    while let Some((identity, parent_selected)) = pending.pop() {
        if let Some(facts) = summaries.function_facts(identity) {
            for closure in &facts.body.formed_closures {
                let selected = parent_selected && closure.selected;
                let first_authored = formed.authored.insert(closure.path);
                let first_selected = selected && formed.selected.insert(closure.path);
                if first_authored || first_selected {
                    pending.push((AstFunctionIdentity::Authored(closure.path), selected));
                }
            }
        }
    }
    formed
}

#[derive(Clone, Copy)]
struct SymbolicMethod<'a> {
    trait_name: StringId,
    requirement: &'a ResolvedTraitRequirement,
    guarantees: ConstraintSet,
}

#[derive(Clone, Copy)]
enum MissingGuarantee<'a> {
    Local {
        method: SymbolicMethod<'a>,
        call: SourceSpan,
    },
    Imported(&'a Arc<PublicSymbolicGuaranteeWitness>),
}

impl MissingGuarantee<'_> {
    fn diagnostic(
        self,
        constraint: ExecutionConstraint,
        constraint_span: SourceSpan,
        traits: &TraitEnvironment,
        strings: &mut StringTable,
    ) -> DiagnosticDraft {
        match self {
            Self::Local { method, call } => {
                let diagnostic = constraints::missing_bound_method_guarantee(
                    constraint,
                    method.trait_name,
                    method.requirement.name,
                    Some(call),
                    constraint_span,
                );
                traits.with_requirement_label(diagnostic, method.requirement)
            }
            Self::Imported(witness) => {
                let mut diagnostic = constraints::missing_bound_method_guarantee(
                    constraint,
                    strings.intern(&witness.trait_name),
                    strings.intern(&witness.method_name),
                    Some(witness.call.span),
                    constraint_span,
                )
                .with_primary_frozen_identity_handle(
                    FrozenIdentityHandle::for_domain(witness.call.package.as_ref().clone()),
                );
                if let Some(site) = &witness.requirement {
                    let label = diagnostic.label_count();
                    diagnostic = diagnostic
                        .with_label(
                            Some(site.span),
                            Some(LabelDraftMessage::TraitRequirementSite),
                        )
                        .with_label_frozen_identity_handle(
                            label,
                            FrozenIdentityHandle::for_domain(site.package.as_ref().clone()),
                        );
                }
                diagnostic
            }
        }
    }

    fn publish(
        self,
        package: &Arc<StablePackageIdentity>,
        traits: &TraitEnvironment,
        strings: &StringTable,
        captured: &mut FxHashMap<SourceSpan, Arc<PublicSymbolicGuaranteeWitness>>,
    ) -> Arc<PublicSymbolicGuaranteeWitness> {
        match self {
            Self::Imported(witness) => Arc::clone(witness),
            Self::Local { method, call } => Arc::clone(captured.entry(call).or_insert_with(|| {
                let requirement =
                    traits
                        .requirement_diagnostic_site(method.requirement)
                        .map(|(span, owner)| PublicSymbolicGuaranteeSite {
                            span,
                            package: Arc::clone(
                                owner
                                    .and_then(FrozenIdentityHandle::shared_domain)
                                    .unwrap_or(package),
                            ),
                        });
                Arc::new(PublicSymbolicGuaranteeWitness {
                    trait_name: strings.resolve(method.trait_name).into(),
                    method_name: strings.resolve(method.requirement.name).into(),
                    call: PublicSymbolicGuaranteeSite {
                        span: call,
                        package: Arc::clone(package),
                    },
                    requirement,
                })
            })),
        }
    }
}

pub(crate) struct TemplateGuaranteeValidationInput<'a> {
    pub(crate) summaries: &'a AstBuiltinFailureSummaries,
    pub(crate) boundaries: &'a [AstConstraintBoundary],
    pub(crate) traits: &'a TraitEnvironment,
    pub(crate) templates: &'a FxHashMap<PathId, GenericFunctionTemplate>,
    pub(crate) sites: &'a FxHashMap<SourceSpan, TemplateCall>,

    pub(crate) published_paths: &'a FxHashSet<PathId>,
    pub(crate) package: Option<&'a StablePackageIdentity>,
}

/// Check the guarantees of symbolic calls and retain the dependencies of public templates.
/// Concrete calls and other hazards remain the executable verifier's work.
pub(crate) fn validate_template_call_guarantees<'a>(
    bodies: impl Iterator<Item = &'a AstNode>,
    input: TemplateGuaranteeValidationInput<'_>,
    strings: &mut StringTable,
) -> Result<FxHashMap<PathId, Arc<[PublicSymbolicGuaranteeDependency]>>, DiagnosticDraft> {
    let TemplateGuaranteeValidationInput {
        summaries,
        boundaries,
        traits,
        templates,
        sites,
        published_paths,
        package,
    } = input;
    if sites.is_empty() || (boundaries.is_empty() && published_paths.is_empty()) {
        return Ok(FxHashMap::default());
    }
    let body_paths = bodies.filter_map(|node| match &node.kind {
        NodeKind::Function(path, _, _) => Some(*path),
        _ => None,
    });
    // Nodes are generic parameter slots, not functions: a helper taking two readers
    // must not transfer the second reader's obligations onto the first.
    type Slot = (PathId, usize);
    let mut callers: FxHashMap<Slot, Vec<(Slot, SourceSpan, bool)>> = FxHashMap::default();
    let mut direct = Vec::new();
    let mut imported = Vec::new();
    let mut seen_imports = FxHashSet::default();
    for caller in body_paths {
        let Some(facts) = summaries.function_facts(AstFunctionIdentity::Authored(caller)) else {
            continue;
        };
        for &SelectedSourceCall {
            span: site,
            executable,
        } in &facts.selected_source_calls
        {
            match sites.get(&site) {
                Some(TemplateCall::BoundMethod {
                    parameter,
                    trait_id,
                    requirement,
                }) => {
                    let method = symbolic_method(traits, *trait_id, *requirement);
                    direct.push(((caller, *parameter), site, executable, method));
                }
                Some(TemplateCall::Forward { callee, slots }) => {
                    if let Some(template) = templates.get(callee)
                        && !template.symbolic_guarantee_dependencies.is_empty()
                        && seen_imports.insert(*callee)
                    {
                        imported.push((*callee, template.symbolic_guarantee_dependencies.as_ref()));
                    }
                    for &(destination, source) in slots {
                        callers.entry((*callee, destination)).or_default().push((
                            (caller, source),
                            site,
                            executable,
                        ));
                    }
                }
                None => (),
            }
        }
    }
    if direct.is_empty() && imported.is_empty() {
        return Ok(FxHashMap::default());
    }

    let package = package
        .filter(|_| !published_paths.is_empty())
        .map(|package| Arc::new(package.clone()));
    let mut published: FxHashMap<PathId, Vec<PublicSymbolicGuaranteeDependency>> =
        FxHashMap::default();
    let mut captured = FxHashMap::default();
    let mut token_positions = FxHashMap::default();
    for constraint in ExecutionConstraint::ALL {
        // Only fast-math proof follows selected calls without an executable edge.
        let contributes =
            |executable| executable || constraint == ExecutionConstraint::NotUseFastMath;
        let mut visited = FxHashSet::default();
        let mut witnesses = FxHashMap::default();
        let mut pending = Vec::new();
        for &(slot, call, executable, method) in &direct {
            if contributes(executable) && !method.guarantees.contains(constraint) {
                pending.push((slot, Some(call), MissingGuarantee::Local { method, call }));
            }
        }
        for &(path, dependencies) in &imported {
            for dependency in dependencies {
                if dependency.constraint == constraint
                    && callers.contains_key(&(path, dependency.parameter))
                {
                    // The provider is a root of this graph, not a call site in this module.
                    pending.push((
                        (path, dependency.parameter),
                        None,
                        MissingGuarantee::Imported(&dependency.witness),
                    ));
                }
            }
        }

        while let Some((slot, site, witness)) = pending.pop() {
            if let Some(site) = site {
                witnesses.entry((slot.0, site)).or_insert(witness);
            }
            if !visited.insert(slot) {
                continue;
            }
            if let Some(package) = &package
                && published_paths.contains(&slot.0)
            {
                published
                    .entry(slot.0)
                    .or_default()
                    .push(PublicSymbolicGuaranteeDependency {
                        parameter: slot.1,
                        constraint,
                        witness: witness.publish(package, traits, strings, &mut captured),
                    });
            }
            if let Some(edges) = callers.get(&slot) {
                pending.extend(edges.iter().filter_map(|&(caller, call, executable)| {
                    contributes(executable).then_some((caller, Some(call), witness))
                }));
            }
        }

        for boundary in boundaries {
            let AstFunctionIdentity::Authored(path) = boundary.function else {
                continue;
            };
            let Some(constraint_span) = boundary.required.span(constraint) else {
                continue;
            };
            let Some(facts) = summaries.function_facts(boundary.function) else {
                continue;
            };
            // A skipped handler contributes fast evidence to a live enclosing statement,
            // but an annotation wholly inside the handler has no live boundary.
            let mut within_boundary = |site| {
                boundary.statement.is_none_or(|statement| {
                    within_statement(site, statement, templates, &mut token_positions)
                })
            };
            if boundary.statement.is_some()
                && !facts
                    .live_statement_sites()
                    .iter()
                    .copied()
                    .any(&mut within_boundary)
            {
                continue;
            }
            // The selected caller site must be inside the prefix. The original missing
            // guarantee may be in an entirely different helper or source domain.
            for &SelectedSourceCall { span, .. } in &facts.selected_source_calls {
                if let Some(&witness) = witnesses.get(&(path, span))
                    && within_boundary(span)
                {
                    return Err(witness.diagnostic(constraint, constraint_span, traits, strings));
                }
            }
        }
    }
    Ok(published
        .into_iter()
        .map(|(path, mut dependencies)| {
            dependencies.sort_by_key(|dependency| dependency.parameter);
            (path, dependencies.into())
        })
        .collect())
}

pub(crate) fn symbolic_call_is_infallible(
    call: Option<&TemplateCall>,
    traits: &TraitEnvironment,
) -> bool {
    matches!(call, Some(TemplateCall::BoundMethod { trait_id, requirement, .. })
        if symbolic_method(traits, *trait_id, *requirement).guarantees.contains(ExecutionConstraint::NotFail))
}

fn symbolic_method(
    traits: &TraitEnvironment,
    trait_id: TraitId,
    requirement_id: TraitRequirementId,
) -> SymbolicMethod<'_> {
    let definition = traits.get(trait_id).expect("selected symbolic trait");
    let requirement = definition
        .requirements
        .iter()
        .find(|member| member.id == requirement_id)
        .expect("selected symbolic requirement");
    SymbolicMethod {
        trait_name: definition.name,
        requirement,
        guarantees: requirement.method().expect("selected method").constraints,
    }
}

fn within_statement(
    call: SourceSpan,
    statement: AstConstraintStatementSpan,
    templates: &FxHashMap<PathId, GenericFunctionTemplate>,
    token_positions: &mut FxHashMap<SourceId, FxHashMap<LocalSpan, usize>>,
) -> bool {
    if let Some(within) = inline_span_within(call, statement.start, statement.end) {
        return within;
    }
    // The call and boundary endpoints are authored tokens. Compare their physical token
    // positions when an extended span cannot be resolved by the inline codec.
    let positions = token_positions.entry(call.source()).or_insert_with(|| {
        templates
            .values()
            .filter_map(|template| template.body_tokens.as_ref())
            .find(|body| body.donor_source_id() == call.source())
            .into_iter()
            .flat_map(|body| body.canonical_view().0.spans().iter().copied())
            .enumerate()
            .map(|(index, span)| (span, index))
            .collect()
    });
    matches!(
        (positions.get(&statement.start.local()), positions.get(&call.local()), positions.get(&statement.end.local())),
        (Some(start), Some(call), Some(end)) if start <= call && call <= end
    )
}
