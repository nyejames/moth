//! HIR fixture support for frontend and backend unit tests.
//!
//! WHAT: wraps synthetic AST-to-HIR lowering, and constructs HIR expression, statement and
//!       local nodes directly for tests that start below lowering.
//! WHY: these helpers sit at the HIR boundary and must not depend on borrow validation. HIR is
//!      the first backend-facing semantic IR, so node construction is language-owned rather than
//!      target-owned and both backends consume these constructors instead of copying them.

use crate::compiler_frontend::ast::expressions::expression_store::{AstExpressionBuilder, ExprId};
use crate::compiler_frontend::ast::generic_functions::registered_type_projection;
use crate::compiler_frontend::ast::templates::template::Template;
use crate::compiler_frontend::ast::templates::template::{Style, TemplateType};
use crate::compiler_frontend::ast::templates::tir::{
    TemplateIrBuilder, TemplateIrStore, TemplateIrSummary, TemplateTirPhase, TemplateTirReference,
    TemplateViewContext,
};
use crate::compiler_frontend::ast::{Ast, AstBuildResult};
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeProjectionContext;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{TypeId, builtin_type_ids};
use crate::compiler_frontend::external_packages::{CallTarget, ExternalPackageRegistry};
use crate::compiler_frontend::hir::blocks::HirLocal;
use crate::compiler_frontend::hir::expression_store::HirExpressionStore;
use crate::compiler_frontend::hir::expressions::{HirExpression, HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::functions::{
    HirFunctionOriginLookup, PrivateFunctionOriginSeed,
};
use crate::compiler_frontend::hir::hir_builder::lower_module;
use crate::compiler_frontend::hir::ids::{
    BlockId, FunctionId, HirNodeId, HirValueId, LocalId, RegionId,
};
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::operators::HirBinOp;
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::reachability::{statement_call_target, terminator_call_target};
use crate::compiler_frontend::hir::statements::{HirStatement, HirStatementKind};
use crate::compiler_frontend::module_compilation::generated::install_generated_request_contracts;
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::public_call_summary::PublicCallSummary;
use crate::compiler_frontend::public_interface::{
    ConcreteCallSummaryRecord, DirectExportSeed, LocalPublicInterface, ProviderDependencyKind,
    PublicInterfaceDraft, PublicInterfaceDraftBuilder, PublicInterfaceDraftBuilderInput,
    PublicSemanticInterface, SourceProviderDependency, SourceProviderDependencySet,
};
use crate::compiler_frontend::semantic_identity::{
    ExportBinding, ModuleRootRole, OriginDeclarationId, OriginTypeCategory, PublicExportRoute,
    StableModuleOriginIdentity, StablePackageIdentity,
};
use crate::compiler_frontend::source::{SourceId, SourceSpan};
use crate::compiler_frontend::symbols::identity::DependencyShellId;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tests::ast_fixture_support::test_source_location;
use crate::compiler_frontend::tests::external_package_support::default_external_package_registry;
use crate::compiler_frontend::tests::parse_support::{
    SingleFileInterface, ast_first_error_rendered_message, freeze_ast_diagnostic_failure,
    parse_single_file_ast_build_result, parse_single_file_with_interface,
};
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::FixedScalarValue;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

/// One lowered fixture module paired with the environment that owns its semantic type ids.
///
/// WHAT: dereferences to the HIR module so ordinary fixture code keeps treating the result as a
///       module while borrow-validation tests can pass the defining environment.
/// WHY: hand-built and parsed fixtures discard their `TypeEnvironment` at the lowering seam, but
///      type-class queries are only correct against the defining environment.
#[derive(Clone)]
pub(crate) struct LoweredHirFixture {
    pub(crate) hir_module: HirModule,
    pub(crate) type_environment: TypeEnvironment,
}

impl std::ops::Deref for LoweredHirFixture {
    type Target = HirModule;

    fn deref(&self) -> &Self::Target {
        &self.hir_module
    }
}

impl std::ops::DerefMut for LoweredHirFixture {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.hir_module
    }
}

/// A parsed module with the production declaring-type registrations installed before lowering.
/// Tests that deliberately exercise unresolved identities should use `lower_hir` instead.
pub(crate) struct PreparedHirFixture {
    pub(crate) hir: LoweredHirFixture,
    pub(crate) packages: Arc<ExternalPackageRegistry>,
    pub(crate) paths: PathInternerFork,
    pub(crate) strings: StringTable,
}

enum FixtureInterface {
    Donor(DirectExportSeed),
    Relay,
}

impl PreparedHirFixture {
    pub(crate) fn new(source: &str) -> Self {
        let (build, paths, strings) =
            parse_single_file_ast_build_result(source).expect("fixture should parse");
        Self::from_build(build, paths, strings, None).0
    }

    fn from_build(
        build: AstBuildResult,
        mut paths: PathInternerFork,
        mut strings: StringTable,
        interface: Option<FixtureInterface>,
    ) -> (Self, Option<PublicInterfaceDraft>) {
        let stable_functions = interface.is_some();
        let AstBuildResult {
            mut ast,
            public_interface_projection_input,
            materialisation_context,
            module_resources,
            deferred_generic_requests,
            assertion_validation_generic_requests,
            ..
        } = build;
        let mut declaring =
            materialisation_context.expect("module fixture retains declaring types");
        let packages = default_external_package_registry(&mut strings);
        let resources = module_resources
            .as_ref()
            .map(|resources| resources.borrow());

        let (origin, draft, function_seeds, public_origins, nominal_origins) = match interface {
            Some(FixtureInterface::Donor(seed)) => {
                let origin = seed.module_origin().clone();
                let nominal_origins = seed
                    .local_origins()
                    .iter()
                    .filter_map(|(path, origin)| match origin {
                        OriginDeclarationId::Type(origin)
                            if origin.category() == OriginTypeCategory::Custom =>
                        {
                            Some((*path, origin.clone()))
                        }
                        _ => None,
                    })
                    .collect();
                let projected =
                    PublicInterfaceDraftBuilder::new(PublicInterfaceDraftBuilderInput {
                        export_seed: seed,
                        public_interface_projection_input,
                        public_source_nominal_type_origins: &nominal_origins,
                        public_source_trait_origins: &Default::default(),
                        type_environment: &ast.type_environment,
                        external_registry: &packages,
                        string_table: &strings,
                        path_fork: &paths,
                        generic_function_templates: declaring
                            .context()
                            .generic_function_templates(),
                        const_values: &ast.const_values,
                        module_resources: resources.as_deref(),
                    })
                    .build(&mut Default::default())
                    .expect("fixture donor declaration should project from authored source");
                let public_origins = projected
                    .callable_seeds
                    .into_iter()
                    .map(|seed| (seed.path, seed.origin))
                    .collect();
                (
                    origin,
                    Some(projected.draft),
                    projected.function_origin_seeds,
                    public_origins,
                    nominal_origins,
                )
            }
            interface => {
                let (path, role) = if interface.is_some() {
                    ("relay/@entry.moth", ModuleRootRole::Entry)
                } else {
                    ("main", ModuleRootRole::Normal)
                };
                (
                    fixture_module_origin(path, role),
                    None,
                    Vec::new(),
                    Default::default(),
                    Default::default(),
                )
            }
        };

        let empty_resources = ModuleResourceTable::new();
        let private_seeds = declaring
            .install_concrete_executable_contracts(
                &ast.const_values,
                &origin,
                &public_origins,
                &nominal_origins,
                resources.as_deref().unwrap_or(&empty_resources),
                &paths,
            )
            .expect("fixture nominal identities should install before lowering");
        let context = declaring.context();
        install_generated_request_contracts(
            deferred_generic_requests
                .iter()
                .chain(&assertion_validation_generic_requests),
            context,
            context.generic_function_templates(),
            &packages,
            &paths,
            &mut ast,
            &mut Default::default(),
        )
        .expect("fixture generic call contracts should install before lowering");
        drop(resources);

        // A prepared fixture may stand in for a generated owner. Put the captured
        // canonical names for its real declaration handles in the lowering arena.
        let declaring_types = &declaring.context().type_environment;
        for (path, ty) in declaring_types.nominal_path_bindings() {
            let Some(nominal) = ast.type_environment.nominal_id_for_path(&path) else {
                continue;
            };
            assert_eq!(
                ast.type_environment.type_id_for_nominal_id(nominal),
                Some(ty)
            );
            if ast
                .type_environment
                .canonical_identity_for_type_id(ty)
                .is_none()
                && let Some(identity) = declaring_types.canonical_identity_for_type_id(ty)
            {
                ast.type_environment
                    .register_canonical_identity(identity.clone(), ty)
                    .expect("prepared fixture owns the declaring nominal");
            }
        }

        let origin_lookup = if stable_functions {
            HirFunctionOriginLookup::from_public_and_private_seeds(
                function_seeds,
                private_seeds
                    .into_iter()
                    .map(|(path, origin)| PrivateFunctionOriginSeed { path, origin })
                    .collect(),
            )
            .expect("fixture function origins should be unique")
        } else {
            HirFunctionOriginLookup::default()
        };
        let lowered = lower_module(
            ast,
            &mut strings,
            &mut paths,
            origin_lookup,
            None,
            Default::default(),
            &packages,
        )
        .expect("HIR lowering should succeed");
        (
            Self {
                hir: LoweredHirFixture {
                    hir_module: lowered.hir_module,
                    type_environment: lowered.type_environment,
                },
                packages,
                paths,
                strings,
            },
            draft,
        )
    }

    pub(crate) fn type_projection(&self) -> CanonicalTypeProjectionContext<'_> {
        registered_type_projection(&self.hir.type_environment, &self.packages)
    }
}

fn fixture_module_origin(path: &str, role: ModuleRootRole) -> StableModuleOriginIdentity {
    StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("prepared-hir-fixture"),
        path.to_owned(),
        role,
    )
}

/// Publish a donor summary and bind it into a separately lowered relay.
pub(crate) struct ImportedCallFixture {
    pub(crate) donor: PreparedHirFixture,
    draft: PublicInterfaceDraft,
}

impl ImportedCallFixture {
    /// Parse an `@mod.moth` donor with one `$export` callable.
    pub(crate) fn new(donor_source: &str) -> Self {
        let origin = fixture_module_origin("donor/@mod.moth", ModuleRootRole::Normal);
        let parsed =
            parse_single_file_with_interface(donor_source, SingleFileInterface::Donor(&origin))
                .unwrap_or_else(|failure| {
                    panic!(
                        "donor should parse: {}",
                        ast_first_error_rendered_message(&freeze_ast_diagnostic_failure(failure)),
                    )
                });
        let (donor, draft) = PreparedHirFixture::from_build(
            parsed.build,
            parsed.paths,
            parsed.strings,
            Some(FixtureInterface::Donor(
                parsed
                    .export_seed
                    .expect("donor should have an export seed"),
            )),
        );
        Self {
            donor,
            draft: draft.expect("donor should have a public interface draft"),
        }
    }

    /// Publish the supplied HIR-derived summary, then bind the relay's donor dependency.
    pub(crate) fn lower_relay(
        &self,
        donor_function: FunctionId,
        summary: PublicCallSummary,
        relay_source: &str,
    ) -> PreparedHirFixture {
        self.lower_relay_with_ordered(donor_function, summary, relay_source, None)
    }

    pub(crate) fn lower_relay_with_ordered(
        &self,
        donor_function: FunctionId,
        summary: PublicCallSummary,
        relay_source: &str,
        ordered: Option<
            &Arc<crate::compiler_frontend::public_call_summary::typed::lane::OrderedDescriptor>,
        >,
    ) -> PreparedHirFixture {
        let interface = self.publish_donor(donor_function, summary, ordered);
        let origin = interface.concrete_call_summaries[0].origin.clone();
        self.lower_from_donor_interface(relay_source, ordered, interface, &origin)
    }

    pub(crate) fn publish_donor(
        &self,
        donor_function: FunctionId,
        summary: PublicCallSummary,
        ordered: Option<
            &Arc<crate::compiler_frontend::public_call_summary::typed::lane::OrderedDescriptor>,
        >,
    ) -> PublicSemanticInterface {
        let (origin, _) = self
            .donor
            .hir
            .function_ids_by_origin
            .iter()
            .find(|&(_, function)| *function == donor_function)
            .expect("donor function should have a public HIR origin");
        PublicSemanticInterface::close_from_local(
            LocalPublicInterface {
                draft: self.draft.clone(),
                ordered_call_descriptors: ordered
                    .into_iter()
                    .map(|descriptor| (origin.clone(), descriptor.clone()))
                    .collect(),
                concrete_call_summaries: vec![ConcreteCallSummaryRecord {
                    origin: origin.clone(),
                    summary,
                }],
            },
            &SourceProviderDependencySet::default(),
            &self.donor.packages,
        )
        .expect("donor summary should pass public interface admission")
    }

    fn lower_from_donor_interface(
        &self,
        relay_source: &str,
        ordered: Option<
            &Arc<crate::compiler_frontend::public_call_summary::typed::lane::OrderedDescriptor>,
        >,
        interface: PublicSemanticInterface,
        origin: &crate::compiler_frontend::semantic_identity::OriginFunctionId,
    ) -> PreparedHirFixture {
        let interface = if let Some(ordered) = ordered {
            let facade_origin = fixture_module_origin("facade/@mod.moth", ModuleRootRole::Normal);
            let bindings = interface
                .export_bindings
                .iter()
                .map(|binding| {
                    ExportBinding::new(
                        facade_origin.clone(),
                        binding.route().clone(),
                        binding.public_name().to_owned(),
                        binding.origin().clone(),
                    )
                })
                .collect();
            let dependencies = SourceProviderDependencySet::new(vec![SourceProviderDependency {
                kind: ProviderDependencyKind::Authored {
                    shell: DependencyShellId::new(SourceId::from_index(0), 0),
                    route: PublicExportRoute::ROOT,
                },
                interface: &interface,
            }])
            .unwrap();
            let facade = PublicSemanticInterface::close_from_local(
                LocalPublicInterface {
                    draft: PublicInterfaceDraft {
                        module_origin: facade_origin,
                        export_bindings: bindings,
                        export_diagnostic_provenance: Vec::new(),
                        binding_exports: Vec::new(),
                        declarations: Vec::new(),
                    },
                    concrete_call_summaries: Vec::new(),
                    ordered_call_descriptors: Vec::new(),
                },
                &dependencies,
                &self.donor.packages,
            )
            .expect("facade closes over the selected provider");
            assert!(Arc::ptr_eq(
                facade.ordered_call_descriptor(origin).unwrap(),
                ordered
            ));
            facade
        } else {
            interface
        };
        let parsed =
            parse_single_file_with_interface(relay_source, SingleFileInterface::Relay(&interface))
                .unwrap_or_else(|failure| {
                    panic!(
                        "relay should bind the closed interface: {}",
                        ast_first_error_rendered_message(&freeze_ast_diagnostic_failure(failure)),
                    )
                });
        let (relay, _) = PreparedHirFixture::from_build(
            parsed.build,
            parsed.paths,
            parsed.strings,
            Some(FixtureInterface::Relay),
        );
        assert_eq!(
            relay.hir.imported_call_summaries.get(origin),
            Some(&interface.concrete_call_summaries[0].summary),
            "relay should retain the admitted donor summary"
        );
        let target = CallTarget::CrossModule(origin.clone());
        assert!(
            relay.hir.blocks.iter().any(|block| {
                terminator_call_target(&block.terminator) == Some(&target)
                    || block
                        .statements
                        .iter()
                        .any(|statement| statement_call_target(&statement.kind) == Some(&target))
            }),
            "relay should lower a call to the donor's cross-module target"
        );
        relay
    }
}

pub(crate) fn lower_hir(
    ast: Ast,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
    external_packages: &ExternalPackageRegistry,
) -> LoweredHirFixture {
    let lowered = lower_hir_result(ast, string_table, path_fork, external_packages);
    LoweredHirFixture {
        hir_module: lowered.hir_module,
        type_environment: lowered.type_environment,
    }
}

/// Lowers one parsed fixture and keeps the paired type environment.
///
/// WHY: backend tests that consume real source need the exact environment the producer lowered
///      against, rather than reconstructing one from HIR node types.
pub(crate) fn lower_hir_result(
    ast: Ast,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
    external_packages: &ExternalPackageRegistry,
) -> crate::compiler_frontend::module_metadata::HirLoweringResult {
    lower_module(
        ast,
        string_table,
        path_fork,
        HirFunctionOriginLookup::default(),
        None,
        Default::default(),
        external_packages,
    )
    .expect("HIR lowering should succeed")
}

/// Builds a malformed raw-template expression for HIR boundary invariant tests.
///
/// AST finalization should replace this shape with an owned runtime handoff. The
/// returned shared store keeps the deliberately unnormalized template's TIR identity valid.
pub(crate) fn raw_template_expression_for_hir_invariant(
    expression_builder: &mut AstExpressionBuilder,
    kind: TemplateType,
    span: Option<SourceSpan>,
    value_mode: ValueMode,
) -> (ExprId, Rc<RefCell<TemplateIrStore>>) {
    let store_handle = Rc::new(RefCell::new(TemplateIrStore::new()));
    let context = TemplateViewContext::default();
    let template_id = {
        let mut store = store_handle.borrow_mut();
        let mut builder = TemplateIrBuilder::new(&mut store);
        let root = builder.push_sequence_node(vec![], span);
        builder.finish_template(
            root,
            Style::default(),
            kind.clone(),
            TemplateIrSummary::empty(),
            span,
        )
    };
    let template = Template {
        tir_reference: TemplateTirReference {
            root: template_id,
            phase: TemplateTirPhase::Parsed,
            context,
        },
        span,
        body_only_directive_span: None,
    };

    let expression = expression_builder
        .template(template, value_mode)
        .expect("raw template invariant fixture must have a valid build-time row");
    (expression.id(), store_handle)
}

// ---------------------------------------------------------------------------
//  Direct HIR node construction
//
//  These append plain HIR rows to the fixture's module store and return the row-position IDs.
//  Both backends consume the same representation, while target-specific fixture setup stays local.
// ---------------------------------------------------------------------------

pub(crate) fn expression(
    kind: HirExpressionKind,
    ty: TypeId,
    region: RegionId,
    value_kind: ValueKind,
    expressions: &mut HirExpressionStore,
) -> HirValueId {
    expressions
        .append_expression(HirExpression {
            kind,
            ty,
            value_kind,
            region,
            span: None,
        })
        .expect("test expression should fit the HIR expression store")
}

pub(crate) fn fixed_scalar_expression(
    value: FixedScalarValue,
    ty: TypeId,
    region: RegionId,
    expressions: &mut HirExpressionStore,
) -> HirValueId {
    expression(
        HirExpressionKind::FixedScalar(value),
        ty,
        region,
        ValueKind::Const,
        expressions,
    )
}

pub(crate) fn bool_expression(
    value: bool,
    ty: TypeId,
    region: RegionId,
    expressions: &mut HirExpressionStore,
) -> HirValueId {
    expression(
        HirExpressionKind::Bool(value),
        ty,
        region,
        ValueKind::Const,
        expressions,
    )
}

pub(crate) fn string_expression(
    value: &str,
    ty: TypeId,
    region: RegionId,
    expressions: &mut HirExpressionStore,
) -> HirValueId {
    expression(
        HirExpressionKind::StringLiteral(value.to_owned()),
        ty,
        region,
        ValueKind::Const,
        expressions,
    )
}

pub(crate) fn statement(id: u32, kind: HirStatementKind, line: i32) -> HirStatement {
    HirStatement {
        id: HirNodeId(id),
        kind,
        span: test_source_location(line),
    }
}

/// Compare `local` with an existing value at the start of a block and return the new statement.
///
/// A value also reports the roots read before it in its expression. This second use of `value`
/// therefore names `local`, which the first use must not.
pub(crate) fn insert_leading_comparison(
    hir: &mut HirModule,
    block: BlockId,
    local: LocalId,
    value: HirValueId,
) -> HirNodeId {
    let (ty, region) = hir
        .blocks
        .iter()
        .flat_map(|block| &block.locals)
        .find(|candidate| candidate.id == local)
        .map(|local| (local.ty, local.region))
        .expect("the compared local should be declared");
    let left = expression(
        HirExpressionKind::Load(HirPlace::local(local)),
        ty,
        region,
        ValueKind::Place,
        &mut hir.expressions,
    );
    let comparison = expression(
        HirExpressionKind::BinOp {
            left,
            op: HirBinOp::Eq,
            right: value,
        },
        builtin_type_ids::BOOL,
        region,
        ValueKind::RValue,
        &mut hir.expressions,
    );
    let next_id = hir
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .map(|statement| statement.id.0 + 1)
        .max()
        .unwrap_or(0);
    let read = HirStatement {
        id: HirNodeId(next_id),
        kind: HirStatementKind::Expr(comparison),
        span: None,
    };
    let id = read.id;
    hir.side_table.map_statement(None, &read);
    hir.blocks[block.0 as usize].statements.insert(0, read);
    id
}

pub(crate) fn local(local_id: u32, ty: TypeId, region: RegionId) -> HirLocal {
    HirLocal {
        id: LocalId(local_id),
        ty,
        mutable: true,
        region,
        span: test_source_location(1),
    }
}
