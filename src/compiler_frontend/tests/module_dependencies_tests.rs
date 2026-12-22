//! Dependency sorting regression tests.
//!
//! WHAT: validates topological ordering, cycle detection, deterministic order, and start-function
//!       exclusion from the import dependency graph.
//! WHY: dependency sorting is the single producer of sorted declaration placeholders; any drift
//!      here breaks cross-file visibility and AST constant dependency ordering.

use super::*;
use crate::builder_surface::SourceFileKind;
use crate::builder_surface::external_import_providers::resolution_table::ExternalImportSourceResolutions;
use crate::compiler_frontend::compiler_errors::{CompilationOutcome, CompilationResult};
use crate::compiler_frontend::compiler_messages::PreparedFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::boundary_accumulator::BoundaryAccumulator;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::CircularDependencyView;
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::freeze::InstallMode;
use crate::compiler_frontend::datatypes::parsed::{ParsedCollectionCapacity, ParsedTypeRef};
use crate::compiler_frontend::declaration_syntax::signature_members::SignatureMemberKind;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::headers::SourceTokenOwner;
use crate::compiler_frontend::headers::module_symbols::{PublicExportEntry, PublicExportTarget};
use crate::compiler_frontend::headers::moth_template_prepare::prepare_moth_template_file;
use crate::compiler_frontend::headers::parse_file_headers::{
    BoundModuleHeaders, HeaderKind, HeaderParseOptions, HeaderPreparationFailure,
    LocalDeclarationOrderingHint, bind_module_headers, prepare_file_from_tokens,
    prepare_header_syntax,
};
use crate::compiler_frontend::headers::plain_markdown_prepare::{
    PlainMarkdownPrepareInput, prepare_plain_markdown_file,
};
use crate::compiler_frontend::paths::file_references::{
    PreparedFileReferenceClass, ResolvedFileReference, ResolvedFileReferenceOutcome,
    ResolvedFileReferenceTable, ResolvedFileReferenceTarget,
};
use crate::compiler_frontend::paths::module_roots::ModuleRootTable;
use crate::compiler_frontend::source::{ExtendedSpanBuilder, SourceDatabase};
use crate::compiler_frontend::source_packages::root_file::PreparedSourcePackageRoots;
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::tokenizer::lexer::tokenize;
use crate::compiler_frontend::tokenizer::tokens::TokenizerEntryMode;
use std::path::PathBuf;

fn diagnosed_result(failure: PreparedFailure) -> CompilationResult<()> {
    let PreparedFailure::Diagnosed(batch) = failure else {
        panic!("dependency-cycle test expected a diagnosed failure, got {failure:?}");
    };
    let mut accumulator = BoundaryAccumulator::new();
    accumulator.append_prepared(batch, None);
    accumulator
        .finish(InstallMode::Unfrozen)
        .map(CompilationOutcome::Diagnosed)
}

fn diagnosed_reports(
    result: &CompilationResult<()>,
) -> &crate::compiler_frontend::compiler_messages::diagnostics::report::DiagnosticReportSet {
    match result {
        Ok(CompilationOutcome::Diagnosed(reports)) => reports,
        other => panic!("expected diagnosed dependency result, got {other:?}"),
    }
}

fn parse_module_headers(
    files: &[(&str, &str)],
    entry_path: &str,
) -> (BoundModuleHeaders, StringTable, PathInternerFork) {
    let mut string_table = StringTable::new();
    let external_package_registry = ExternalPackageRegistry::new();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let entry_path_buf = PathBuf::from(entry_path);
    let all_paths = files
        .iter()
        .map(|(path, _)| PathBuf::from(path))
        .collect::<Vec<_>>();
    let source_files =
        SourceDatabase::build(all_paths.iter(), &entry_path_buf, None, &mut string_table)
            .expect("fixture source identities should build");
    let mut path_fork = source_files.fork_path_interner();
    let file_id_for = |path: &str| {
        source_files
            .get_by_canonical_path(&PathBuf::from(path))
            .map(|identity| identity.id)
            .unwrap_or_else(|| panic!("fixture file {path} should have a source identity"))
    };

    let mut prepared_outputs = Vec::with_capacity(files.len());
    let mut const_template_offset = 0usize;
    let mut runtime_fragment_offset = 0usize;
    let mut retained_span_builders = Vec::with_capacity(files.len());

    for (path, source) in files {
        let path_buf = PathBuf::from(path);
        let interned_path = path_fork
            .try_intern_filesystem_path(&path_buf, &mut string_table)
            .expect("test path should be UTF-8");
        let mut span_builder = ExtendedSpanBuilder::new();
        let lexed = tokenize(
            source,
            interned_path,
            TokenizerEntryMode::SourceFile,
            &style_directives,
            &mut string_table,
            &mut path_fork,
            file_id_for(path),
            &mut span_builder,
        )
        .expect("tokenization should succeed");
        let owner = SourceTokenOwner::new(lexed.tokens);
        let path_syntax = lexed.path_syntax;
        let options = crate::compiler_frontend::tests::parse_support::fixture_file_role(
            &path_buf,
            &entry_path_buf,
        )
        .map_or_else(HeaderParseOptions::default, |role| HeaderParseOptions {
            selected_file: Some((file_id_for(path), role)),
            ..Default::default()
        });

        let output = prepare_file_from_tokens(
            owner,
            interned_path,
            path_syntax,
            &options,
            &mut string_table,
            const_template_offset,
            runtime_fragment_offset,
            &mut span_builder,
            &mut path_fork,
        )
        .expect("preparation should succeed");
        // Keep every source's span builder alive for the whole fixture so retained header
        // spans keep their owner table across the binding stage.
        retained_span_builders.push((file_id_for(path), span_builder));

        const_template_offset += output.const_template_count;
        runtime_fragment_offset += output.runtime_fragment_count;
        prepared_outputs.push(output);
    }

    let prepared_syntax = prepare_header_syntax(
        &mut prepared_outputs,
        &mut string_table,
        &mut |source, diagnostic| {
            crate::compiler_frontend::compiler_messages::diagnostics::draft::validate_preparation_draft_spans(
                diagnostic, source,
            )
        },
        &mut path_fork,
    )
    .expect("header syntax preparation should succeed");
    let headers = bind_module_headers(
        prepared_syntax,
        &external_package_registry,
        ExternalImportSourceResolutions::default(),
        &crate::compiler_frontend::public_interface::SourceProviderDependencySet::default(),
        None,
        &source_files,
        &mut string_table,
        &mut path_fork,
    )
    .expect("header binding should succeed");

    (headers, string_table, path_fork)
}

fn header_name(
    header: &crate::compiler_frontend::headers::parse_file_headers::Header,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> String {
    let name = path_fork
        .component(header.declaration_path)
        .expect("header path should contain a declaration name");
    string_table.resolve(name).to_owned()
}

/// One const-dependency fixture and the ordering its row protects.
struct ConstDependencyCase {
    /// The declaration-graph invariant this row protects.
    what: &'static str,
    /// One single-file module source.
    source: &'static str,
    /// Every ordering fact the resolved declaration order must satisfy.
    order: &'static [ExpectedOrder],
}

/// One ordering fact about a resolved declaration order.
enum ExpectedOrder {
    /// Every non-start declaration, in exactly this order.
    Exact(&'static [&'static str]),
    /// The first declaration must sort before the second.
    Before(&'static str, &'static str),
    /// The second declaration retains the first as a Stage 4 prerequisite.
    Prerequisite(&'static str, &'static str),
    NoPrerequisite(&'static str, &'static str),
}

/// A const-body spelling must never hide a retained prerequisite.
///
/// WHAT: one row per spelling the const dependency graph must read: a later const function, a later
///       constant, a shadowing local, a loop binding, a multi-bind target, a named argument, a map
///       key, a renamed payload field and the const-to-const chain.
/// WHY: each row protects a distinct path through the header dependency scan. One table keeps the
///      shared resolution harness explicit and the rows comparable instead of twelve near-verbatim
///      tests.
const CONST_DEPENDENCY_CASES: &[ConstDependencyCase] = &[
    ConstDependencyCase {
        what: "a constant may call a later const function",
        source: concat!(
            "answer #I32 = square(7)\n",
            "square #{value I32  -> I32:\n",
            "    return value\n",
            "}\n",
        ),
        order: &[ExpectedOrder::Exact(&["square", "answer"])],
    },
    ConstDependencyCase {
        what: "a const function may reference a later constant",
        source: concat!(
            "read_later #{value I32  -> I32:\n",
            "    return later_constant\n",
            "}\n",
            "later_constant #I32 = 7\n",
        ),
        order: &[
            ExpectedOrder::Prerequisite("later_constant", "read_later"),
            ExpectedOrder::Before("read_later", "later_constant"),
        ],
    },
    ConstDependencyCase {
        what: "a body-local name must not create a dependency edge",
        source: concat!(
            "imports #I32 = reader(1)\n",
            "reader #{value I32  -> I32:\n",
            "    imports ~= value\n",
            "    return imports\n",
            "}\n",
        ),
        order: &[
            ExpectedOrder::Exact(&["reader", "imports"]),
            ExpectedOrder::NoPrerequisite("imports", "reader"),
        ],
    },
    ConstDependencyCase {
        what: "a typed body-local name must not create a dependency edge",
        source: concat!(
            "imports #I32 = reader(1)\n",
            "reader #{value I32  -> I32:\n",
            "    imports I32 = value\n",
            "    return imports\n",
            "}\n",
        ),
        order: &[
            ExpectedOrder::Exact(&["reader", "imports"]),
            ExpectedOrder::NoPrerequisite("imports", "reader"),
        ],
    },
    ConstDependencyCase {
        what: "a loop binding must not create a dependency edge",
        source: concat!(
            "imports #I32 = reader([1])\n",
            "reader #{values [I32]  -> I32:\n",
            "    loop values |imports| {\n",
            "        return imports\n",
            "    }\n",
            "    return 0\n",
            "}\n",
        ),
        order: &[
            ExpectedOrder::Exact(&["reader", "imports"]),
            ExpectedOrder::NoPrerequisite("imports", "reader"),
        ],
    },
    ConstDependencyCase {
        what: "a multi-bind target must not create a dependency edge",
        source: concat!(
            "imports #I32 = reader(1)\n",
            "reader #{value I32  -> I32:\n",
            "    imports, other I32 = value, value\n",
            "    return imports + other\n",
            "}\n",
        ),
        order: &[
            ExpectedOrder::Exact(&["reader", "imports"]),
            ExpectedOrder::NoPrerequisite("imports", "reader"),
        ],
    },
    ConstDependencyCase {
        what: "a named argument must not hide a constant reference",
        source: concat!(
            "sum #{left I32, right I32  -> I32:\n",
            "    return left + right\n",
            "}\n",
            "use_name #{  -> I32:\n",
            "    return sum(a, right = a)\n",
            "}\n",
            "a #I32 = 1\n",
        ),
        order: &[
            ExpectedOrder::Prerequisite("a", "use_name"),
            ExpectedOrder::Prerequisite("sum", "use_name"),
        ],
    },
    ConstDependencyCase {
        what: "field and named-argument spellings must not hide a constant reference",
        source: concat!(
            "holder #{value I32  -> I32:\n",
            "    record ~= Holder(x = 0)\n",
            "    ~record.x = value\n",
            "    return x\n",
            "}\n",
            "x #I32 = 1\n",
        ),
        order: &[ExpectedOrder::Prerequisite("x", "holder")],
    },
    ConstDependencyCase {
        what: "map entry spellings must not hide constant references",
        source: concat!(
            "map_user #{  -> I32:\n",
            "    mapping ~= [a = 1, b = 2]\n",
            "    return a\n",
            "}\n",
            "a #I32 = 1\n",
            "b #I32 = 2\n",
        ),
        order: &[ExpectedOrder::Prerequisite("a", "map_user")],
    },
    ConstDependencyCase {
        what: "a renamed payload field must not create a dependency edge",
        source: concat!(
            "Status = (:\n",
            "    Failed = ( value I32 ),\n",
            ")\n",
            "holder #{status Status  -> I32:\n",
            "    if status {\n",
            "        case Failed |value as captured|: return captured\n",
            "    }\n",
            "    return 0\n",
            "}\n",
            "value #I32 = 1\n",
        ),
        order: &[
            ExpectedOrder::Before("holder", "value"),
            ExpectedOrder::NoPrerequisite("value", "holder"),
        ],
    },
    ConstDependencyCase {
        what: "a guard argument must remain a dependency reference",
        source: concat!(
            "Status = (:\n",
            "    Failed = ( value I32 ),\n",
            ")\n",
            "holder #{status Status  -> I32:\n",
            "    if status {\n",
            "        case Failed |value as captured| if positive(threshold): return captured\n",
            "    }\n",
            "    return 0\n",
            "}\n",
            "threshold #I32 = 1\n",
            "positive #{value I32  -> Bool:\n",
            "    return value > 0\n",
            "}\n",
        ),
        order: &[
            ExpectedOrder::Prerequisite("threshold", "holder"),
            ExpectedOrder::Prerequisite("positive", "holder"),
        ],
    },
    ConstDependencyCase {
        what: "an indirect forward constant through a const function is legal",
        source: concat!(
            "first #I32 = bridge(1)\n",
            "bridge #{value I32  -> I32:\n",
            "    return later\n",
            "}\n",
            "later #I32 = 2\n",
        ),
        order: &[
            ExpectedOrder::Prerequisite("later", "bridge"),
            ExpectedOrder::Before("bridge", "first"),
        ],
    },
];

#[test]
fn const_parameter_defaults_keep_slot_prerequisites_separate_from_callable_edges() {
    let source = concat!(
        "capacity #I32 = 2\n",
        "select #{value I32 = make_default(), items [capacity I32] = [capacity] -> I32:\n",
        "    return value + capacity\n",
        "}\n",
        "make_default #{-> I32:\n",
        "    return select(1, [1])\n",
        "}\n",
    );
    let (headers, mut string_table, mut path_fork) =
        parse_module_headers(&[("src/@entry.moth", source)], "src/@entry.moth");
    let header = |name: &str| {
        headers
            .headers
            .iter()
            .find(|header| header_name(header, &string_table, &path_fork) == name)
            .expect("expected declaration")
    };
    let select = header("select");
    let select_path = select.declaration_path;
    let HeaderKind::Function { signature, .. } = &select.kind else {
        panic!("expected function");
    };
    let value_slot = signature.parameters[0].id;
    let items_slot = signature.parameters[1].id;
    let capacity = header("capacity").declaration_path;
    let make_default = header("make_default").declaration_path;

    for fact in [
        OrderingFact::TypeValue,
        OrderingFact::ConstBody,
        OrderingFact::ParameterDefault(items_slot),
    ] {
        assert!(
            select
                .local_ordering_hints
                .iter()
                .any(|hint| hint.path() == capacity && hint.fact() == fact),
            "the capacity, body and default occurrences retain their distinct owners"
        );
    }

    let sorted = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("a default-only call must not create a declaration cycle");
    let prerequisites = sorted
        .module_symbols
        .const_declaration_prerequisites
        .as_ref()
        .expect("free const functions retain prerequisites");
    let has = |owner, target| prerequisites[&owner].iter().any(|edge| edge.path == target);
    assert!(has(select_path, capacity));
    assert!(has(items_slot, capacity));
    assert!(has(value_slot, make_default));
    assert!(!has(select_path, make_default));
    assert!(has(make_default, select_path));
}

#[test]
fn field_defaults_retain_bare_qualified_and_namespace_prerequisites() {
    let (headers, mut string_table, mut path_fork) = parse_module_headers(
        &[
            ("src/@entry.moth", "@shapes ShapeBox\n"),
            (
                "src/shapes.moth",
                "@numbers as data\n\
                 Point = (value I32)\n\
                 ShapeBox = (first I32 = later.value, second I32 = @shapes later.value, third I32 = data.shared)\n\
                 later #= Point(7)\n",
            ),
            ("src/numbers.moth", "shared #I32 = 8\n"),
        ],
        "src/@entry.moth",
    );
    let header = |name| {
        headers
            .headers
            .iter()
            .find(|header| header_name(header, &string_table, &path_fork) == name)
            .expect("expected declaration")
    };
    let HeaderKind::Custom { members, .. } = &header("ShapeBox").kind else {
        panic!("expected Custom Type");
    };
    let fields: Vec<_> = members.fields.iter().map(|field| field.id).collect();
    let later = header("later").declaration_path;
    let shared = header("shared").declaration_path;

    let sorted = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("field defaults must retain independent prerequisites");
    let prerequisites = sorted
        .module_symbols
        .const_declaration_prerequisites
        .as_ref()
        .expect("expected default prerequisites");
    for (field, target) in [(fields[0], later), (fields[1], later), (fields[2], shared)] {
        assert!(
            prerequisites
                .get(&field)
                .is_some_and(|edges| edges.iter().any(|edge| edge.path == target))
        );
    }
}

#[test]
fn const_declaration_dependencies_order_by_the_declaration_graph() {
    for case in CONST_DEPENDENCY_CASES {
        let (headers, mut string_table, mut path_fork) =
            parse_module_headers(&[("src/@entry.moth", case.source)], "src/@entry.moth");

        let sorted = resolve_module_dependencies(
            headers,
            &ContentSourceTargets::empty(),
            &mut string_table,
            &mut path_fork,
        )
        .expect(case.what);

        let order = sorted
            .headers
            .iter()
            .filter(|header| !matches!(header.kind, HeaderKind::StartFunction { .. }))
            .map(|header| header_name(header, &string_table, &path_fork))
            .collect::<Vec<_>>();
        let position = |name: &str| {
            order
                .iter()
                .position(|candidate| candidate == name)
                .unwrap_or_else(|| panic!("{}: {name} is missing from {order:?}", case.what))
        };

        for expectation in case.order {
            match expectation {
                ExpectedOrder::Exact(expected) => assert_eq!(
                    order.iter().map(String::as_str).collect::<Vec<_>>(),
                    *expected,
                    "{}",
                    case.what
                ),
                ExpectedOrder::Before(first, second) => assert!(
                    position(first) < position(second),
                    "{}: {first} must sort before {second}: {order:?}",
                    case.what
                ),
                ExpectedOrder::Prerequisite(target, owner)
                | ExpectedOrder::NoPrerequisite(target, owner) => {
                    let path = |name: &str| {
                        sorted
                            .headers
                            .iter()
                            .find(|header| header_name(header, &string_table, &path_fork) == name)
                            .expect("expected dependency declaration")
                            .declaration_path
                    };
                    let prerequisites = sorted
                        .module_symbols
                        .const_declaration_prerequisites
                        .as_ref()
                        .expect("expected retained prerequisites");
                    let retained = prerequisites
                        .get(&path(owner))
                        .is_some_and(|edges| edges.iter().any(|edge| edge.path == path(target)));
                    let expected = matches!(expectation, ExpectedOrder::Prerequisite(..));
                    assert_eq!(
                        retained, expected,
                        "{}: unexpected prerequisite {owner} -> {target}",
                        case.what
                    );
                }
            }
        }
    }
}

#[test]
fn sorts_strict_top_level_dependencies_before_dependents_and_appends_start_last() {
    let (headers, mut string_table, mut path_fork) = parse_module_headers(
        &[
            ("src/a.moth", "@b middle\ntop #middle = middle\n"),
            ("src/b.moth", "@c thing\nmiddle #thing = thing\n"),
            ("src/c.moth", "thing #I32 = 1\n"),
        ],
        "src/a.moth",
    );

    let sorted = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("dependency sort should pass");

    let non_start_order = sorted
        .headers
        .iter()
        .filter(|header| !matches!(header.kind, HeaderKind::StartFunction { .. }))
        .map(|header| header_name(header, &string_table, &path_fork))
        .collect::<Vec<_>>();

    assert_eq!(non_start_order, vec!["thing", "middle", "top"]);
    assert!(matches!(
        sorted.headers.last().map(|header| &header.kind),
        Some(HeaderKind::StartFunction { .. })
    ));

    let start_order = sorted
        .headers
        .iter()
        .filter(|header| matches!(header.kind, HeaderKind::StartFunction { .. }))
        .map(|header| {
            let mut scratch = Vec::new();
            path_fork.render_portable(header.declaration_path, &string_table, &mut scratch)
        })
        .collect::<Vec<_>>();

    assert_eq!(start_order, vec!["src/a.moth"]);
}

#[test]
fn dependency_sort_preserves_root_activity_metadata() {
    let (headers, mut string_table, mut path_fork) = parse_module_headers(
        &[("src/a.moth", "[:[static]]\n$runtime\n[runtime]\n")],
        "src/a.moth",
    );

    let sorted = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("dependency sorting should preserve root activity metadata");

    assert_eq!(sorted.entry_runtime_fragment_count, 1);
}

#[test]
fn reports_circular_dependencies() {
    // Root-local isolation: the cycle lives between two ordinary helper files. The entry root
    // only reaches the module; it never participates in the helper-to-helper cycle.
    let (headers, mut string_table, mut path_fork) = parse_module_headers(
        &[
            ("src/main.moth", "[: [\"cycle\"]]\n"),
            ("src/a.moth", "@b middle\ntop #middle = middle\n"),
            ("src/b.moth", "@a top\nmiddle #top = top\n"),
        ],
        "src/main.moth",
    );
    let cycle_header_name_span = headers
        .headers
        .iter()
        .find(|header| header_name(header, &string_table, &path_fork) == "middle")
        .map(|header| header.name_span)
        .expect("cycle fixture must contain the middle header");

    let boundary = diagnosed_result(
        resolve_module_dependencies(
            headers,
            &ContentSourceTargets::empty(),
            &mut string_table,
            &mut path_fork,
        )
        .expect_err("cycle should fail dependency sorting"),
    );

    assert_eq!(
        diagnosed_reports(&boundary)
            .iter()
            .filter(|(_, diagnostic)| diagnostic.family_view::<CircularDependencyView>().is_some())
            .count(),
        1,
        "the same cycle must be reported only once"
    );
    let mut cycle_path_scratch = Vec::new();
    let (report, cycle_diagnostic, cycle_facts) = diagnosed_reports(&boundary)
        .iter()
        .find_map(|(report, diagnostic)| {
            let facts = diagnostic.family_view::<CircularDependencyView>()?;
            let path = path_fork.render_portable_frozen(
                facts.path,
                report.context().strings(),
                &mut cycle_path_scratch,
            );
            (path.contains("top") || path.contains("middle")).then_some((report, diagnostic, facts))
        })
        .unwrap_or_else(|| panic!("expected a cycle diagnostic, got: {boundary:?}"));
    assert_eq!(cycle_diagnostic.descriptor().code, "MOTH-RULE-0033");
    let rendered_cycle_path = path_fork.render_portable_frozen(
        cycle_facts.path,
        report.context().strings(),
        &mut cycle_path_scratch,
    );
    assert!(rendered_cycle_path.contains("top") || rendered_cycle_path.contains("middle"));
    let actual_span = match cycle_diagnostic.primary_site() {
        SiteRef::Local(span) => span,
        site => panic!("cycle should retain its exact local header span, got {site:?}"),
    };
    assert_eq!(
        Some(actual_span),
        cycle_header_name_span,
        "cycle diagnostics must retain the exact owning header name span"
    );
}

#[test]
fn reports_independent_cycles_after_a_shared_ancestor() {
    let (headers, mut string_table, mut path_fork) = parse_module_headers(
        &[
            ("src/main.moth", "[: [\"cycles\"]]\n"),
            (
                "src/a.moth",
                "@b middle\n@d other\nfirst #= middle + other\n",
            ),
            ("src/b.moth", "@c last\nmiddle #= last\n"),
            ("src/c.moth", "@b middle\nlast #= middle\n"),
            ("src/d.moth", "@e final_value\nother #= final_value\n"),
            ("src/e.moth", "@d other\nfinal_value #= other\n"),
        ],
        "src/main.moth",
    );
    let boundary = diagnosed_result(
        resolve_module_dependencies(
            headers,
            &ContentSourceTargets::empty(),
            &mut string_table,
            &mut path_fork,
        )
        .expect_err("both cycles should fail dependency sorting"),
    );

    assert_eq!(
        diagnosed_reports(&boundary)
            .iter()
            .filter(|(_, diagnostic)| diagnostic.family_view::<CircularDependencyView>().is_some())
            .count(),
        2,
        "each independent cycle must retain one diagnostic"
    );
}

#[test]
fn constant_initializer_creates_dependency_sort_edge() {
    // WHY: constant initializer references create dependency edges that the sorting pass must
    // respect.
    let (headers, mut string_table, mut path_fork) = parse_module_headers(
        &[
            // value_holder's initializer references value.
            // That reference creates a dependency edge from value_holder to value.
            ("src/a.moth", "@b value\nvalue_holder #= value\n"),
            ("src/b.moth", "value #I32 = 42\n"),
        ],
        "src/a.moth",
    );

    let sorted = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("sort must succeed — constant initializer edges are resolved by headers");

    let non_start_names: Vec<_> = sorted
        .headers
        .iter()
        .filter(|h| !matches!(h.kind, HeaderKind::StartFunction { .. }))
        .map(|h| header_name(h, &string_table, &path_fork))
        .collect();

    // Both headers must be present and value must precede value_holder.
    assert_eq!(
        non_start_names,
        vec!["value", "value_holder"],
        "constant initializer dependency must order value before value_holder"
    );
}

#[test]
fn same_file_backward_constant_reference_is_accepted() {
    // WHY: a constant that references an earlier constant in the same file is a backward
    // reference and must be accepted in source order.
    let (headers, mut string_table, mut path_fork) = parse_module_headers(
        &[("src/a.moth", "value #I32 = 42\nvalue_holder #= value\n")],
        "src/a.moth",
    );

    let sorted = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("same-file backward constant reference should be accepted");

    let non_start_names: Vec<_> = sorted
        .headers
        .iter()
        .filter(|h| !matches!(h.kind, HeaderKind::StartFunction { .. }))
        .map(|h| header_name(h, &string_table, &path_fork))
        .collect();

    assert_eq!(
        non_start_names,
        vec!["value", "value_holder"],
        "same-file backward constant reference should preserve source order"
    );
    let typed_constant = sorted.module_symbols.ordered_semantic_declarations[0]
        .declaration
        .as_ref()
        .expect("the typed constant retains its header declaration");
    assert_eq!(
        typed_constant.type_id,
        crate::compiler_frontend::datatypes::builtin_type_ids::fixed_scalar(
            moth_lexical::numeric::fixed_scalar::FixedScalar::I32,
        ),
        "pending constant references retain the exact seeded annotation identity",
    );
}

#[test]
fn function_body_references_do_not_influence_header_provided_sort_order() {
    // WHY: function body references are AST/body-phase concerns, not
    // header-provided top-level dependency edges. Sorting should preserve source order
    // for otherwise-independent declarations.
    let (headers, mut string_table, mut path_fork) = parse_module_headers(
        &[(
            "src/a.moth",
            "first{  -> I32:\n    return second()\n}\n\nsecond{  -> I32:\n    return 1\n}\n",
        )],
        "src/a.moth",
    );

    let sorted = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("dependency sort should ignore body-only references");

    let non_start_names: Vec<_> = sorted
        .headers
        .iter()
        .filter(|header| !matches!(header.kind, HeaderKind::StartFunction { .. }))
        .map(|header| header_name(header, &string_table, &path_fork))
        .collect();

    assert_eq!(
        non_start_names,
        vec!["first", "second"],
        "function body call graph must not perturb strict header sorting"
    );
}

#[test]
fn function_error_return_dependency_orders_error_type_before_function() {
    // WHY: `T!` is signature metadata, not a body reference. Header dependency sorting must
    // order imported error payload declarations before functions that expose them.
    let (headers, mut string_table, mut path_fork) = parse_module_headers(
        &[
            (
                "src/app.moth",
                "@errors AppError\nparse{  -> I32, AppError!:\n    return 1\n}\n",
            ),
            ("src/errors.moth", "AppError = (message String)\n"),
        ],
        "src/app.moth",
    );

    let sorted = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("error return dependency should be sortable");

    let non_start_names: Vec<_> = sorted
        .headers
        .iter()
        .filter(|header| !matches!(header.kind, HeaderKind::StartFunction { .. }))
        .map(|header| header_name(header, &string_table, &path_fork))
        .collect();

    assert_eq!(
        non_start_names,
        vec!["AppError", "parse"],
        "error payload type must be sorted before the fallible function signature"
    );
}

#[test]
fn capacity_reference_in_collection_type_orders_constant_before_user() {
    // WHY: bare capacity constants in fixed collection types create value-namespace
    // dependency edges to the referenced constant, even when the declaration is not a constant.
    let (headers, mut string_table, mut path_fork) = parse_module_headers(
        &[
            (
                "src/a.moth",
                "@b capacity\nmake {items ~[capacity I32]  -> I32:\n    return 1\n}\n",
            ),
            ("src/b.moth", "capacity #I32 = 64\n"),
        ],
        "src/a.moth",
    );

    let sorted = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("sort must succeed — capacity reference edges are resolved by headers");

    let non_start_names: Vec<_> = sorted
        .headers
        .iter()
        .filter(|h| !matches!(h.kind, HeaderKind::StartFunction { .. }))
        .map(|h| header_name(h, &string_table, &path_fork))
        .collect();

    assert_eq!(
        non_start_names,
        vec!["capacity", "make"],
        "capacity constant must be sorted before the declaration that uses it"
    );
}

#[test]
fn capacity_reference_same_file_forward_reference_is_rejected() {
    // WHY: a capacity constant declared after a typed declaration in the same file is a
    // same-file forward constant reference and must be rejected.
    let mut string_table = StringTable::new();
    let external_package_registry = ExternalPackageRegistry::new();
    let options = HeaderParseOptions::default();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let entry_path = PathBuf::from("src/a.moth");
    let file_path = PathBuf::from("src/a.moth");
    let source_files = SourceDatabase::build(
        std::iter::once(&file_path),
        &entry_path,
        None,
        &mut string_table,
    )
    .expect("fixture source identity should build");
    let mut path_fork = source_files.fork_path_interner();
    let file_id = source_files
        .get_by_canonical_path(&file_path)
        .expect("fixture source identity should be present")
        .id;
    let interned_path = path_fork
        .try_intern_filesystem_path(&file_path, &mut string_table)
        .expect("test path should be UTF-8");
    let mut span_builder = ExtendedSpanBuilder::new();
    let lexed = tokenize(
        "make {items ~[capacity I32]  -> I32:\n    return 1\n}\ncapacity #I32 = 64\n",
        interned_path,
        TokenizerEntryMode::SourceFile,
        &style_directives,
        &mut string_table,
        &mut path_fork,
        file_id,
        &mut span_builder,
    )
    .expect("tokenization should succeed");
    let owner = SourceTokenOwner::new(lexed.tokens);
    let path_syntax = lexed.path_syntax;

    let output = prepare_file_from_tokens(
        owner,
        interned_path,
        path_syntax,
        &options,
        &mut string_table,
        0,
        0,
        &mut span_builder,
        &mut path_fork,
    )
    .expect("preparation should succeed");
    let prepared_syntax = prepare_header_syntax(
        &mut [output],
        &mut string_table,
        &mut |source, diagnostic| {
            crate::compiler_frontend::compiler_messages::diagnostics::draft::validate_preparation_draft_spans(
                diagnostic, source,
            )
        },
        &mut path_fork,
    )
    .expect("header syntax preparation should succeed");
    let result = bind_module_headers(
        prepared_syntax,
        &external_package_registry,
        ExternalImportSourceResolutions::default(),
        &crate::compiler_frontend::public_interface::SourceProviderDependencySet::default(),
        None,
        &source_files,
        &mut string_table,
        &mut path_fork,
    );

    let failure = match result {
        Err(failure) => failure,
        Ok(_) => panic!("same-file forward capacity reference should fail during header parsing"),
    };
    let HeaderPreparationFailure::Diagnosed(bag) = failure else {
        panic!("same-file forward capacity reference should be a diagnosed failure: {failure:?}");
    };

    let compact =
        crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test(
            bag, None,
        );
    let found = compact.views().any(|diagnostic| {
        diagnostic.reason_key()
            == Some("compile_time_evaluation_error.same_file_forward_constant_reference")
    });

    assert!(
        found,
        "expected a same-file forward constant reference diagnostic"
    );
}

#[test]
fn capacity_reference_in_function_signature_creates_dependency_edge() {
    let (headers, mut string_table, mut path_fork) = parse_module_headers(
        &[
            (
                "src/a.moth",
                "@b size\nmake {items ~[size I32]  -> I32:\n    return 1\n}\n",
            ),
            ("src/b.moth", "size #I32 = 8\n"),
        ],
        "src/a.moth",
    );

    let sorted = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("sort must succeed");

    let non_start_names: Vec<_> = sorted
        .headers
        .iter()
        .filter(|h| !matches!(h.kind, HeaderKind::StartFunction { .. }))
        .map(|h| header_name(h, &string_table, &path_fork))
        .collect();

    assert_eq!(
        non_start_names,
        vec!["size", "make"],
        "capacity reference in function parameter must order constant before function"
    );
}

#[test]
fn capacity_reference_in_type_alias_creates_dependency_edge() {
    let (headers, mut string_table, mut path_fork) = parse_module_headers(
        &[
            ("src/a.moth", "@b limit\nItems as [limit I32]\n"),
            ("src/b.moth", "limit #I32 = 16\n"),
        ],
        "src/a.moth",
    );

    let sorted = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("sort must succeed");

    let non_start_names: Vec<_> = sorted
        .headers
        .iter()
        .filter(|h| !matches!(h.kind, HeaderKind::StartFunction { .. }))
        .map(|h| header_name(h, &string_table, &path_fork))
        .collect();

    assert_eq!(
        non_start_names,
        vec!["limit", "Items"],
        "capacity reference in type alias must order constant before alias"
    );
}

#[test]
fn capacity_references_across_header_type_surfaces_create_dependency_edges() {
    let (headers, mut string_table, mut path_fork) = parse_module_headers(
        &[
            (
                "src/a.moth",
                "@b limit\n\
                 Buffer = (\n\
                     items [limit I32],\n\
                 )\n\
                 Status = (: Pending = (\n\
                     items [limit I32],\n\
                 )\n\
                 )\n\
                 make{  -> [limit I32]:\n\
                     return []\n\
                 }\n",
            ),
            ("src/b.moth", "limit #I32 = 16\n"),
        ],
        "src/a.moth",
    );

    let sorted = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("sort must succeed");

    let non_start_names: Vec<_> = sorted
        .headers
        .iter()
        .filter(|h| !matches!(h.kind, HeaderKind::StartFunction { .. }))
        .map(|h| header_name(h, &string_table, &path_fork))
        .collect();

    assert_eq!(
        non_start_names,
        vec!["limit", "Buffer", "Status", "make"],
        "capacity references in fields, payloads, and returns must order the constant first"
    );
}

#[test]
fn binds_each_supported_type_capacity_occurrence_before_edge_deduplication() {
    let (headers, string_table, path_fork) = parse_module_headers(
        &[(
            "src/app.moth",
            "rows #I32 = 2\n\
             cols #I32 = 3\n\
             Row = (value I32)\n\
             Wrapper type T = (value T)\n\
             Grid as [rows [cols Row]]\n\
             Panel = (first Wrapper of [rows Row], field Grid, resized [cols Row], repeated [rows Row], again [cols Row])\n",
        )],
        "src/app.moth",
    );
    let header = |name| {
        headers
            .headers
            .iter()
            .find(|header| header_name(header, &string_table, &path_fork) == name)
            .unwrap()
    };
    let rows = header("rows").declaration_path;
    let cols = header("cols").declaration_path;
    let row = header("Row").declaration_path;
    let grid = header("Grid");

    fn capacity_element(
        annotation: &ParsedTypeRef,
        expected_binding: Option<PathId>,
    ) -> &ParsedTypeRef {
        let ParsedTypeRef::Collection {
            element,
            fixed_capacity:
                Some(ParsedCollectionCapacity::BareConstant {
                    span: Some(_),
                    local_binding,
                    ..
                }),
            ..
        } = annotation
        else {
            panic!("expected an authored bare-capacity collection");
        };
        assert_eq!(*local_binding, expected_binding);
        element
    }

    let HeaderKind::TypeAlias { target } = &grid.kind else {
        panic!("expected Grid alias");
    };
    let inner = capacity_element(target, Some(rows));
    assert!(matches!(
        capacity_element(inner, Some(cols)),
        ParsedTypeRef::Named { span: Some(_), local_binding: Some(path), .. } if *path == row
    ));

    let HeaderKind::Custom { members, .. } = &header("Panel").kind else {
        panic!("expected Panel struct");
    };
    let fields = &members.fields;
    let field_index = |name: &str| -> usize {
        fields
            .iter()
            .position(|field| {
                path_fork
                    .component(field.id)
                    .is_some_and(|component| string_table.resolve(component) == name)
            })
            .unwrap_or_else(|| panic!("expected field {name}"))
    };
    let field_type = |name| match &fields[field_index(name)].kind {
        SignatureMemberKind::DeclaredType(annotation) => annotation,
        other => panic!("expected type on {name}, got {other:?}"),
    };
    let first = field_type("first");
    let field = field_type("field");
    let resized = field_type("resized");
    let again = field_type("again");
    let repeated = field_type("repeated");
    let ParsedTypeRef::Applied { arguments, .. } = first else {
        panic!("expected applied type in the first field");
    };
    capacity_element(&arguments[0], None);
    assert!(matches!(
        field,
        ParsedTypeRef::Named { span: Some(_), local_binding: Some(path), .. }
            if *path == grid.declaration_path
    ));
    // Two eligible occurrences of the same constant must both bind, not only the first.
    capacity_element(resized, Some(cols));
    capacity_element(again, Some(cols));
    capacity_element(repeated, Some(rows));
}

#[test]
fn qualified_alias_target_orders_provider_declaration_before_alias() {
    let (headers, mut string_table, mut path_fork) = parse_module_headers(
        &[
            (
                "src/app.moth",
                "@models as models\nAlias as models.Target\n",
            ),
            ("src/models.moth", "Target = (value I32)\n"),
        ],
        "src/app.moth",
    );

    let sorted = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("qualified alias target should create a sortable dependency edge");
    assert!(matches!(
        &sorted.headers[1].kind,
        HeaderKind::TypeAlias {
            target: ParsedTypeRef::Qualified { span: Some(_), local_binding: Some(path), .. },
        } if *path == sorted.headers[0].declaration_path
    ));
    let non_start_names: Vec<_> = sorted
        .headers
        .iter()
        .filter(|header| !matches!(header.kind, HeaderKind::StartFunction { .. }))
        .map(|header| header_name(header, &string_table, &path_fork))
        .collect();

    assert_eq!(
        non_start_names,
        vec!["Target", "Alias"],
        "qualified alias target must order the provider declaration first"
    );
}

#[test]
fn qualified_type_hint_ignores_colliding_structural_provider_path() {
    let (headers, mut string_table, mut path_fork) = parse_module_headers(
        &[
            (
                "src/app.moth",
                "@models as models\n\
                 @models/Target as other\n\
                 Alias as models.Target\n",
            ),
            ("src/models.moth", "Target = (value I32)\n"),
            ("src/models/Target.moth", "Other = (value I32)\n"),
        ],
        "src/app.moth",
    );

    let sorted = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("qualified type spelling must not collide with a structural provider path");
    let positions = sorted
        .headers
        .iter()
        .enumerate()
        .filter(|(_, header)| !matches!(header.kind, HeaderKind::StartFunction { .. }))
        .map(|(index, header)| (header_name(header, &string_table, &path_fork), index))
        .collect::<Vec<_>>();
    let position = |name: &str| {
        positions
            .iter()
            .find(|(candidate, _)| candidate == name)
            .map(|(_, index)| *index)
            .unwrap_or_else(|| panic!("expected {name} declaration in {positions:?}"))
    };

    assert!(
        position("Target") < position("Alias"),
        "qualified namespace resolution must win over an unrelated matching dependency path: {positions:?}"
    );
}

#[test]
fn qualified_alias_in_struct_field_orders_provider_declaration_before_struct() {
    let (headers, mut string_table, mut path_fork) = parse_module_headers(
        &[
            (
                "src/app.moth",
                "@models as models\nHolder = (value models.Target)\n",
            ),
            ("src/models.moth", "Target = (value I32)\n"),
        ],
        "src/app.moth",
    );

    let sorted = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("qualified struct field type should create a sortable dependency edge");
    let non_start_names: Vec<_> = sorted
        .headers
        .iter()
        .filter(|header| !matches!(header.kind, HeaderKind::StartFunction { .. }))
        .map(|header| header_name(header, &string_table, &path_fork))
        .collect();

    assert_eq!(
        non_start_names,
        vec!["Target", "Holder"],
        "qualified struct field type must order the provider declaration first"
    );
}

#[test]
fn qualified_alias_transitively_waits_for_fixed_capacity_constant() {
    let (headers, mut string_table, mut path_fork) = parse_module_headers(
        &[
            ("src/app.moth", "@limits as limits\nNames as limits.Fixed\n"),
            (
                "src/limits.moth",
                "limit #I32 = 2\nFixed as [limit String]\n",
            ),
        ],
        "src/app.moth",
    );

    let sorted = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("qualified fixed-capacity alias should create sortable dependency edges");
    let non_start_names: Vec<_> = sorted
        .headers
        .iter()
        .filter(|header| !matches!(header.kind, HeaderKind::StartFunction { .. }))
        .map(|header| header_name(header, &string_table, &path_fork))
        .collect();

    assert_eq!(
        non_start_names,
        vec!["limit", "Fixed", "Names"],
        "qualified alias must retain the provider alias's transitive capacity ordering"
    );
}

#[test]
fn qualified_aliases_with_duplicate_terminal_names_keep_distinct_edges() {
    let (headers, mut string_table, mut path_fork) = parse_module_headers(
        &[
            (
                "src/app.moth",
                "@left as left\n\
                 @right as right\n\
                 Holder = (left left.Shared, right right.Shared)\n",
            ),
            ("src/left.moth", "Shared = (value I32)\n"),
            ("src/right.moth", "Shared = (value I32)\n"),
        ],
        "src/app.moth",
    );

    let sorted = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("qualified duplicate terminal names should remain sortable");
    let positions: Vec<_> = sorted
        .headers
        .iter()
        .enumerate()
        .filter(|(_, header)| !matches!(header.kind, HeaderKind::StartFunction { .. }))
        .map(|(index, header)| (header_name(header, &string_table, &path_fork), index))
        .collect();
    let holder_position = positions
        .iter()
        .find(|(name, _)| name == "Holder")
        .map(|(_, index)| *index)
        .expect("expected Holder declaration");
    let shared_positions: Vec<_> = positions
        .iter()
        .filter(|(name, _)| name == "Shared")
        .map(|(_, index)| *index)
        .collect();

    assert_eq!(shared_positions.len(), 2);
    assert!(
        shared_positions
            .iter()
            .all(|index| *index < holder_position),
        "both namespace-qualified Shared declarations must precede Holder"
    );
}

#[test]
fn qualified_alias_cycle_reports_circular_dependency() {
    let (headers, mut string_table, mut path_fork) = parse_module_headers(
        &[
            ("src/app.moth", "@a as a\nCycle as a.A\n"),
            ("src/a.moth", "@b as b\nA as b.B\n"),
            ("src/b.moth", "@a as a\nB as a.A\n"),
        ],
        "src/app.moth",
    );

    let boundary = diagnosed_result(
        resolve_module_dependencies(
            headers,
            &ContentSourceTargets::empty(),
            &mut string_table,
            &mut path_fork,
        )
        .expect_err("qualified aliases that reference each other must form a cycle"),
    );
    assert!(
        diagnosed_reports(&boundary).iter().any(|(_, diagnostic)| {
            diagnostic.family_view::<CircularDependencyView>().is_some()
        }),
        "qualified alias cycle should retain the circular-dependency diagnostic: {boundary:?}"
    );
}
#[test]
fn trait_requirement_type_dependencies_order_required_type_before_trait() {
    let (headers, mut string_table, mut path_fork) = parse_module_headers(
        &[
            (
                "src/traits.moth",
                "@types Message\n\
                 DISPLAYABLE = {\n\
                     display {This -> Message}\n\
                 }\n",
            ),
            ("src/types.moth", "Message = ( text String )\n"),
        ],
        "src/traits.moth",
    );

    let sorted = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("sort must succeed");

    let non_start_names: Vec<_> = sorted
        .headers
        .iter()
        .filter(|header| !matches!(header.kind, HeaderKind::StartFunction { .. }))
        .map(|header| header_name(header, &string_table, &path_fork))
        .collect();

    assert_eq!(
        non_start_names,
        vec!["Message", "DISPLAYABLE"],
        "trait requirement signatures must order imported type surfaces before the trait"
    );
}

#[test]
fn trait_conformance_references_do_not_create_dependency_sort_edges() {
    let (headers, mut string_table, mut path_fork) = parse_module_headers(
        &[
            (
                "src/app.moth",
                "@traits DISPLAYABLE\n\
                 Label = ( text String )\n\
                 Label must DISPLAYABLE\n",
            ),
            (
                "src/traits.moth",
                "DISPLAYABLE = {\n\
                     display {This -> String}\n\
                 }\n",
            ),
        ],
        "src/app.moth",
    );

    let sorted = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("sort must succeed");

    let conformance_position = sorted
        .headers
        .iter()
        .position(|header| matches!(header.kind, HeaderKind::TraitConformance { .. }))
        .expect("expected a conformance header");
    let trait_position = sorted
        .headers
        .iter()
        .position(|header| header_name(header, &string_table, &path_fork) == "DISPLAYABLE")
        .expect("expected imported trait header");

    assert!(
        conformance_position < trait_position,
        "conformance references are resolved by AST after trait definitions are registered, so \
         they intentionally do not add dependency-sort edges"
    );
}

#[test]
fn trait_incompatibility_references_do_not_create_dependency_sort_edges() {
    let (headers, mut string_table, mut path_fork) = parse_module_headers(
        &[
            (
                "src/app.moth",
                "@traits SERIALIZABLE\n\
                 DISPLAYABLE = {}\n\
                 DISPLAYABLE must not SERIALIZABLE\n",
            ),
            ("src/traits.moth", "SERIALIZABLE = {}\n"),
        ],
        "src/app.moth",
    );

    let sorted = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("sort must succeed");

    let incompatibility_position = sorted
        .headers
        .iter()
        .position(|header| matches!(header.kind, HeaderKind::TraitIncompatibility { .. }))
        .expect("expected an incompatibility header");
    let imported_trait_position = sorted
        .headers
        .iter()
        .position(|header| header_name(header, &string_table, &path_fork) == "SERIALIZABLE")
        .expect("expected imported trait header");

    assert!(
        incompatibility_position < imported_trait_position,
        "trait incompatibility references are resolved by AST after trait definitions are \
         registered, so they intentionally do not add dependency-sort edges"
    );
}

/// Build the `helper/Widget` ordering fixture with the export entry at `route`.
fn source_package_public_export_ordering_fixture(
    route: Option<&str>,
) -> (BoundModuleHeaders, StringTable, PathInternerFork) {
    let (mut headers, mut string_table, mut path_fork) = parse_module_headers(
        &[("src/page.moth", "needs_widget #String = \"ok\"\n")],
        "src/page.moth",
    );

    let helper_prefix = string_table.intern("helper");
    let widget_name = string_table.intern("Widget");
    let public_export_path = path_fork
        .try_intern_components(&[helper_prefix, widget_name])
        .expect("test path fits");
    let concrete_target = path_fork
        .try_intern_filesystem_path(
            &PathBuf::from("lib/helper/internal/Widget"),
            &mut string_table,
        )
        .expect("test path should be UTF-8");
    let route = route.map(|route| {
        path_fork
            .try_intern_portable_path(route, &mut string_table)
            .expect("test route path fits")
    });

    let dependent_header = headers
        .headers
        .iter_mut()
        .find(|header| header_name(header, &string_table, &path_fork) == "needs_widget")
        .expect("expected dependent header");
    dependent_header
        .local_ordering_hints
        .insert(LocalDeclarationOrderingHint::provider_spelling(
            public_export_path,
        ));

    headers
        .module_symbols
        .source_package_public_exports
        .entry("helper".to_owned())
        .or_default()
        .insert(PublicExportEntry {
            route,
            export_name: widget_name,
            target: PublicExportTarget::SourceDeclaration {
                path: concrete_target,
            },
        });

    (headers, string_table, path_fork)
}

#[test]
fn source_package_public_export_dependency_edges_do_not_require_concrete_header_paths() {
    let (headers, mut string_table, mut path_fork) =
        source_package_public_export_ordering_fixture(None);

    let sorted = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("public export dependency path should be accepted without a graph header");

    let non_start_names: Vec<_> = sorted
        .headers
        .iter()
        .filter(|header| !matches!(header.kind, HeaderKind::StartFunction { .. }))
        .map(|header| header_name(header, &string_table, &path_fork))
        .collect();

    assert_eq!(
        non_start_names,
        vec!["needs_widget"],
        "source-backed package public export paths may differ from concrete source headers"
    );
}

#[test]
fn source_package_nested_route_export_is_not_a_root_ordering_dependency() {
    let (headers, mut string_table, mut path_fork) =
        source_package_public_export_ordering_fixture(Some("forms"));

    let failure = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect_err("a nested-route export must not satisfy a root-level ordering hint");

    let boundary = diagnosed_result(failure);
    let reports = diagnosed_reports(&boundary);
    assert!(
        reports
            .iter()
            .any(|(_, diagnostic)| diagnostic.descriptor().code == "MOTH-IMPORT-0005"),
        "the root-level hint should remain a missing import target, got: {reports:?}"
    );
}

#[test]
fn external_package_dependency_type_hint_does_not_survive_binding_as_graph_participant() {
    // WHY: syntax preparation records the import spelling for every named type reference
    // uniformly, including virtual or provider imports. Binding must drop import-spelled hints
    // that resolve to external symbols so they never become Stage 3 graph participants.
    let (headers, mut string_table, mut path_fork) = parse_module_headers(
        &[("src/app.moth", "@core/io print\nwidget #print = \"x\"\n")],
        "src/app.moth",
    );

    let widget_header = headers
        .headers
        .iter()
        .find(|header| header_name(header, &string_table, &path_fork) == "widget")
        .expect("expected widget constant header");

    assert!(
        widget_header.local_ordering_hints.is_empty(),
        "external package import-spelled type hints must be dropped at binding, not retained \
         as Stage 3 graph participants"
    );

    let sorted = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("dropped external hints must not perturb Stage 3 sorting");

    let non_start_names: Vec<_> = sorted
        .headers
        .iter()
        .filter(|header| !matches!(header.kind, HeaderKind::StartFunction { .. }))
        .map(|header| header_name(header, &string_table, &path_fork))
        .collect();

    assert_eq!(
        non_start_names,
        vec!["widget"],
        "external import hints must not introduce graph nodes"
    );
}

// ------------------------
//  Content-source declaration ordering
// ------------------------

/// Parse a module whose content sources (`.mtf` templates and `.md` documents) are prepared with
/// their own source-kind preparation paths, alongside ordinary Moth files.
///
/// WHY: the fixture also simulates Stage 0's content resolution — every content-class path row is
/// paired with the fixture file its authored path names — so the returned `ContentSourceTargets`
/// matches what the compiler service derives from the real resolved-reference table.
fn parse_module_headers_with_content_sources(
    moth_files: &[(&str, &str)],
    templates: &[(&str, &str)],
    markdown_files: &[(&str, &str)],
    entry_path: &str,
) -> (
    BoundModuleHeaders,
    ContentSourceTargets,
    StringTable,
    PathInternerFork,
) {
    let mut string_table = StringTable::new();
    let external_package_registry = ExternalPackageRegistry::new();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let entry_path_buf = PathBuf::from(entry_path);

    // One deterministic identity table over every fixture file. The fallback logical-path mode
    // keeps each authored spelling, so graph keys match the fixture layout.
    let all_paths = moth_files
        .iter()
        .chain(templates)
        .chain(markdown_files)
        .map(|(path, _)| PathBuf::from(path))
        .collect::<Vec<_>>();
    let source_files =
        SourceDatabase::build(all_paths.iter(), &entry_path_buf, None, &mut string_table)
            .expect("fixture source identities should build");
    let mut path_fork = source_files.fork_path_interner();
    let file_id_for = |path: &str| {
        source_files
            .get_by_canonical_path(&PathBuf::from(path))
            .map(|identity| identity.id)
            .unwrap_or_else(|| panic!("fixture file {path} should have a source identity"))
    };

    let mut prepared_outputs = Vec::new();
    let mut retained_span_builders = Vec::new();

    for (path, source) in moth_files {
        let path_buf = PathBuf::from(path);
        let interned_path = path_fork
            .try_intern_filesystem_path(&path_buf, &mut string_table)
            .expect("test path should be UTF-8");
        let mut span_builder = ExtendedSpanBuilder::new();
        let lexed = tokenize(
            source,
            interned_path,
            TokenizerEntryMode::SourceFile,
            &style_directives,
            &mut string_table,
            &mut path_fork,
            file_id_for(path),
            &mut span_builder,
        )
        .expect("tokenization should succeed");
        let owner = SourceTokenOwner::new(lexed.tokens);
        let path_syntax = lexed.path_syntax;
        let options = crate::compiler_frontend::tests::parse_support::fixture_file_role(
            &path_buf,
            &entry_path_buf,
        )
        .map_or_else(HeaderParseOptions::default, |role| HeaderParseOptions {
            selected_file: Some((file_id_for(path), role)),
            ..Default::default()
        });
        let output = prepare_file_from_tokens(
            owner,
            interned_path,
            path_syntax,
            &options,
            &mut string_table,
            0,
            0,
            &mut span_builder,
            &mut path_fork,
        )
        .expect("preparation should succeed");

        // Keep every source's builder alive through the sorting and binding assertions below.
        retained_span_builders.push((file_id_for(path), span_builder));
        prepared_outputs.push(output);
    }

    for (path, source) in templates {
        let path_buf = PathBuf::from(path);
        let interned_path = path_fork
            .try_intern_filesystem_path(&path_buf, &mut string_table)
            .expect("test path should be UTF-8");
        let entry_mode = TokenizerEntryMode::for_source_file_kind(SourceFileKind::MothTemplate)
            .expect("Moth template has a tokenizer entry mode");
        let mut span_builder = ExtendedSpanBuilder::new();
        let lexed = tokenize(
            source,
            interned_path,
            entry_mode,
            &style_directives,
            &mut string_table,
            &mut path_fork,
            file_id_for(path),
            &mut span_builder,
        )
        .expect("template tokenization should succeed");
        let owner = SourceTokenOwner::new(lexed.tokens);
        let path_syntax = lexed.path_syntax;
        // The template's retained tokens index the builder's table; prepare while the builder
        // remains available, then retain it for the remainder of this fixture.
        let output = prepare_moth_template_file(
            owner,
            interned_path,
            path_syntax,
            &style_directives,
            &mut string_table,
            &mut path_fork,
        )
        .expect("template preparation should succeed");
        retained_span_builders.push((file_id_for(path), span_builder));
        prepared_outputs.push(output);
    }

    for (path, source) in markdown_files {
        let path_buf = PathBuf::from(path);
        let interned_path = path_fork
            .try_intern_filesystem_path(&path_buf, &mut string_table)
            .expect("test path should be UTF-8");
        let output = prepare_plain_markdown_file(
            PlainMarkdownPrepareInput {
                source_code: source,
                source_file: interned_path,
                file_id: file_id_for(path),
            },
            &mut string_table,
            &mut path_fork,
        )
        .expect("plain Markdown preparation should succeed");
        prepared_outputs.push(output);
    }

    // Simulate Stage 0: every content-class occurrence resolves to the fixture file its authored
    // path names. An occurrence naming no fixture file has no settled content target — Stage 0
    // retains a diagnostic outcome for it — so it gains no resolved row and ordering defers.
    let mut resolved_references = ResolvedFileReferenceTable::new();
    let mut target_path_scratch = Vec::new();
    for output in &prepared_outputs {
        for reference in output.structural_file_references.iter() {
            if reference.class != PreparedFileReferenceClass::ContentSource {
                continue;
            }

            let target_path = path_fork.render_native(
                output
                    .path_syntax
                    .table()
                    .try_path(reference.path_syntax)
                    .expect("prepared reference should point into its path table")
                    .root,
                &string_table,
                &mut target_path_scratch,
            );
            let Some(target) = source_files
                .get_by_canonical_path(&target_path)
                .map(|identity| identity.id)
            else {
                continue;
            };
            let source_file = reference.source_file;
            resolved_references
                .push(ResolvedFileReference {
                    source_file,
                    path_syntax: reference.path_syntax,
                    class: reference.class,
                    outcome: ResolvedFileReferenceOutcome::Target(
                        ResolvedFileReferenceTarget::ContentSource { source: target },
                    ),
                })
                .expect("fixture resolved rows should be unique");
        }
    }
    let content_source_targets = ContentSourceTargets::from_resolved_references(
        &resolved_references,
        &source_files,
        &mut string_table,
        &mut path_fork,
    )
    .expect("content targets should prepare");

    let prepared_syntax = prepare_header_syntax(
        &mut prepared_outputs,
        &mut string_table,
        &mut |source, diagnostic| {
            crate::compiler_frontend::compiler_messages::diagnostics::draft::validate_preparation_draft_spans(
                diagnostic, source,
            )
        },
        &mut path_fork,
    )
    .expect("header syntax preparation should succeed");
    let headers = bind_module_headers(
        prepared_syntax,
        &external_package_registry,
        ExternalImportSourceResolutions::default(),
        &crate::compiler_frontend::public_interface::SourceProviderDependencySet::default(),
        None,
        &source_files,
        &mut string_table,
        &mut path_fork,
    )
    .expect("header binding should succeed");

    (headers, content_source_targets, string_table, path_fork)
}

fn sorted_header_index(
    sorted: &crate::compiler_frontend::module_dependencies::SortedHeaders,
    path_text: &str,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> usize {
    sorted
        .headers
        .iter()
        .position(|header| {
            let mut scratch = Vec::new();
            path_fork.render_portable(header.declaration_path, string_table, &mut scratch)
                == path_text
        })
        .unwrap_or_else(|| panic!("expected a sorted header at {path_text}"))
}

#[test]
fn const_parameter_content_and_qualified_references_keep_slot_ownership() {
    let (headers, targets, mut strings, mut paths) = parse_module_headers_with_content_sources(
        &[
            (
                "@entry.moth",
                concat!(
                    "render #{text String = @docs/intro.mtf, value I32 = @helper answer, ",
                    "other I32 = @helper calculate(), ",
                    "callback {item String = @docs/nested.mtf, nested I32 = @helper nested_answer} -> I32:\n",
                    "    content = @docs/intro.mtf\n",
                    "    return @helper answer\n",
                    "}\n",
                ),
            ),
            (
                "helper.moth",
                "answer #I32 = 2\nnested_answer #I32 = 3\ncalculate #{-> I32: return 1}\n",
            ),
        ],
        &[("docs/intro.mtf", "intro"), ("docs/nested.mtf", "nested")],
        &[],
        "@entry.moth",
    );
    let render = headers
        .headers
        .iter()
        .find(|header| header_name(header, &strings, &paths) == "render")
        .expect("render header");
    let render_path = render.declaration_path;
    let HeaderKind::Function { signature, .. } = &render.kind else {
        panic!("expected function");
    };
    let slots: Vec<_> = signature
        .parameters
        .iter()
        .map(|parameter| parameter.id)
        .collect();
    let sorted = resolve_module_dependencies(headers, &targets, &mut strings, &mut paths)
        .expect("default occurrences must not create declaration cycles");
    let content = sorted.headers
        [sorted_header_index(&sorted, "docs/intro.mtf/content", &strings, &paths)]
    .declaration_path;
    let answer = sorted.headers
        [sorted_header_index(&sorted, "helper.moth/answer", &strings, &paths)]
    .declaration_path;
    let nested_content = sorted.headers
        [sorted_header_index(&sorted, "docs/nested.mtf/content", &strings, &paths)]
    .declaration_path;
    let nested_answer = sorted.headers
        [sorted_header_index(&sorted, "helper.moth/nested_answer", &strings, &paths)]
    .declaration_path;
    let calculate = sorted.headers
        [sorted_header_index(&sorted, "helper.moth/calculate", &strings, &paths)]
    .declaration_path;
    let prerequisites = sorted
        .module_symbols
        .const_declaration_prerequisites
        .as_ref()
        .expect("const callable prerequisites");
    let has = |owner, target| prerequisites[&owner].iter().any(|edge| edge.path == target);
    assert!(has(slots[0], content));
    assert!(has(slots[1], answer));
    assert!(has(render_path, content));
    assert!(has(render_path, answer));
    assert!(has(render_path, nested_content));
    assert!(has(render_path, nested_answer));
    assert!(!prerequisites.get(&slots[3]).is_some_and(|edges| {
        edges
            .iter()
            .any(|edge| edge.path == nested_content || edge.path == nested_answer)
    }));
    assert!(has(slots[2], calculate));
    assert!(!has(render_path, calculate));
}

#[test]
fn content_value_in_parameter_and_field_defaults_keeps_prerequisites() {
    let (headers, content_source_targets, mut string_table, mut path_fork) =
        parse_module_headers_with_content_sources(
            &[(
                "@entry.moth",
                "render {header String = [: [@docs/intro.mtf] ]  -> String:\n\
                 \x20   return header\n\
                 }\n\
                 Card = (\n\
                 \x20   icon String = [: [@legal/notice.md] ],\n\
                 )\n",
            )],
            &[("docs/intro.mtf", "intro template body")],
            &[("legal/notice.md", "# Notice")],
            "@entry.moth",
        );

    let sorted = resolve_module_dependencies(
        headers,
        &content_source_targets,
        &mut string_table,
        &mut path_fork,
    )
    .expect("content ordering should resolve without cycles");

    let render_index =
        sorted_header_index(&sorted, "@entry.moth/render", &string_table, &path_fork);
    let card = sorted
        .headers
        .iter()
        .find(|header| header_name(header, &string_table, &path_fork) == "Card")
        .expect("expected Card");
    let HeaderKind::Custom { members, .. } = &card.kind else {
        panic!("expected Custom Type");
    };
    let field = members.fields[0].id;
    let intro_content_index =
        sorted_header_index(&sorted, "docs/intro.mtf/content", &string_table, &path_fork);
    let notice_content_index = sorted_header_index(
        &sorted,
        "legal/notice.md/content",
        &string_table,
        &path_fork,
    );
    let notice = sorted.headers[notice_content_index].declaration_path;

    assert!(
        intro_content_index < render_index,
        "the parameter default's content constant must sort before the function that folds it"
    );
    assert!(
        sorted
            .module_symbols
            .const_declaration_prerequisites
            .as_ref()
            .and_then(|prerequisites| prerequisites.get(&field))
            .is_some_and(|edges| edges.iter().any(|edge| edge.path == notice)),
        "the field default retains its content prerequisite under the field"
    );
}

#[test]
fn repeated_content_value_occurrences_share_one_resolved_graph_edge() {
    let (parsed, content_source_targets, string_table, path_fork) =
        parse_module_headers_with_content_sources(
            &[("@entry.moth", "[: [@docs/intro.mtf] [@docs/intro.mtf]]\n")],
            &[("docs/intro.mtf", "intro template body")],
            &[],
            "@entry.moth",
        );

    let BoundModuleHeaders {
        headers,
        module_symbols,
        binding_environment,
        ..
    } = parsed;
    let graph = DependencyGraph::from_headers(
        headers,
        &module_symbols.source_package_public_exports,
        &binding_environment.imported_declarations_by_local_path,
        &content_source_targets,
        &module_symbols.source_paths_by_source_id,
    );
    let consumer = graph
        .headers_by_path
        .values()
        .find(|header| header.local_ordering_hints.len() == 2)
        .expect("the repeated content shell should retain both authored hints");

    let edges = graph.sorted_dependency_edges_for_header(consumer, &string_table, &path_fork);
    let content_edges = edges
        .iter()
        .filter(|edge| matches!(edge.kind, DependencyEdgeKind::GraphHeader))
        .collect::<Vec<_>>();

    assert_eq!(
        content_edges.len(),
        1,
        "repeated authored paths should deduplicate at the resolved graph edge"
    );
    assert!(
        content_edges[0].resolved_path.is_some(),
        "content edge should resolve to a graph header"
    );
}
#[test]

fn content_dependency_cycle_is_diagnosed_by_the_ordering_authority() {
    // WHY: the smallest content cycle — intro's content constant depends on license's, and
    // license's depends back on intro's. Discovery must not guard recursion; Stage 3's DFS
    // temp-mark diagnoses the cycle.
    let (headers, content_source_targets, mut string_table, mut path_fork) =
        parse_module_headers_with_content_sources(
            &[(
                "@entry.moth",
                "intro #= @docs/intro.mtf\nlicense #= @legal/license.mtf\n",
            )],
            &[
                ("docs/intro.mtf", "[@legal/license.mtf]"),
                ("legal/license.mtf", "[@docs/intro.mtf]"),
            ],
            &[],
            "@entry.moth",
        );

    let boundary = diagnosed_result(
        resolve_module_dependencies(
            headers,
            &content_source_targets,
            &mut string_table,
            &mut path_fork,
        )
        .expect_err("a real content dependency cycle should fail dependency sorting"),
    );
    let mut cycle_path_scratch = Vec::new();
    let (report, cycle_diagnostic, cycle_facts) = diagnosed_reports(&boundary)
        .iter()
        .find_map(|(report, diagnostic)| {
            let facts = diagnostic.family_view::<CircularDependencyView>()?;
            let path = path_fork.render_portable_frozen(
                facts.path,
                report.context().strings(),
                &mut cycle_path_scratch,
            );
            (path.contains("docs/intro.mtf/content") || path.contains("legal/license.mtf/content"))
                .then_some((report, diagnostic, facts))
        })
        .unwrap_or_else(|| panic!("expected a content cycle diagnostic, got: {boundary:?}"));
    assert_eq!(cycle_diagnostic.descriptor().code, "MOTH-RULE-0033");
    let rendered_cycle_path = path_fork.render_portable_frozen(
        cycle_facts.path,
        report.context().strings(),
        &mut cycle_path_scratch,
    );
    assert!(
        rendered_cycle_path.contains("docs/intro.mtf/content")
            || rendered_cycle_path.contains("legal/license.mtf/content")
    );
    assert!(
        !matches!(cycle_diagnostic.primary_site(), SiteRef::Absent),
        "the cycle diagnostic should point at a content constant's own span"
    );
}
#[test]
fn nested_module_content_reference_orders_through_resolved_targets() {
    // A nested module root (its own @entry.moth below the entry root) compiles with entry-root-
    // relative header keys while its authored @-paths are module-root-relative. Stage 3 resolves
    // the content edge through the Stage 0 resolved target, so the ordering edge still lands on
    // the canonical content constant instead of deferring on a spelling mismatch.
    let mut string_table = StringTable::new();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let external_package_registry = ExternalPackageRegistry::new();
    let options = HeaderParseOptions::default();

    let project_root = PathBuf::from("project-root");
    let root_file = project_root.join("components/@entry.moth");
    let icon_template = project_root.join("components/icon.mtf");
    let source_files = SourceDatabase::build(
        [&root_file, &icon_template],
        &root_file,
        Some(
            &crate::compiler_frontend::paths::path_resolution::ProjectPathResolver::new_with_module_roots(
                project_root.clone(),
                project_root,
                PreparedSourcePackageRoots::default(),
                &crate::builder_surface::SourceFileKindRegistry::default(),
                ModuleRootTable::empty(),
            )
        ),
        &mut string_table,
    )
    .expect("nested fixture identities should build");
    let mut path_fork = source_files.fork_path_interner();

    let root_file_id = source_files
        .get_by_canonical_path(&root_file)
        .expect("root file identity")
        .id;
    let icon_file_id = source_files
        .get_by_canonical_path(&icon_template)
        .expect("icon identity")
        .id;
    let root_logical = source_files
        .logical_path_in_fork(root_file_id, &mut path_fork)
        .expect("root logical path should belong to fixture fork");
    let icon_logical = source_files
        .logical_path_in_fork(icon_file_id, &mut path_fork)
        .expect("icon logical path should belong to fixture fork");

    let mut prepared_outputs = Vec::new();
    let mut retained_span_builders = Vec::new();

    let mut root_span_builder = ExtendedSpanBuilder::new();
    let root_lexed = tokenize(
        "icon #= @icon.mtf\n",
        root_logical,
        TokenizerEntryMode::SourceFile,
        &style_directives,
        &mut string_table,
        &mut path_fork,
        root_file_id,
        &mut root_span_builder,
    )
    .expect("root file should tokenize");
    let root_owner = SourceTokenOwner::new(root_lexed.tokens);
    let root_path_syntax = root_lexed.path_syntax;
    let root_output = prepare_file_from_tokens(
        root_owner,
        root_logical,
        root_path_syntax,
        &options,
        &mut string_table,
        0,
        0,
        &mut root_span_builder,
        &mut path_fork,
    )
    .expect("root file should prepare");

    // The prepared root file keeps its source identity, but its retained tokens still index
    // this builder's table; keep it alive through the binding assertions below.
    retained_span_builders.push((root_file_id, root_span_builder));
    prepared_outputs.push(root_output);

    let mut icon_span_builder = ExtendedSpanBuilder::new();
    let icon_lexed = tokenize(
        "[: icon body]",
        icon_logical,
        TokenizerEntryMode::for_source_file_kind(SourceFileKind::MothTemplate)
            .expect("Moth template has a tokenizer entry mode"),
        &style_directives,
        &mut string_table,
        &mut path_fork,
        icon_file_id,
        &mut icon_span_builder,
    )
    .expect("icon template should tokenize");
    let icon_owner = SourceTokenOwner::new(icon_lexed.tokens);
    let icon_path_syntax = icon_lexed.path_syntax;
    let icon_output = prepare_moth_template_file(
        icon_owner,
        icon_logical,
        icon_path_syntax,
        &style_directives,
        &mut string_table,
        &mut path_fork,
    )
    .expect("icon template should prepare");
    retained_span_builders.push((icon_file_id, icon_span_builder));
    prepared_outputs.push(icon_output);

    // Simulate Stage 0 for the nested module: the module-relative authored occurrence inside
    // `components/@entry.moth` resolves to the icon template's canonical identity.
    let mut resolved_references = ResolvedFileReferenceTable::new();
    let content_row = prepared_outputs[0]
        .structural_file_references
        .iter()
        .find(|reference| reference.class == PreparedFileReferenceClass::ContentSource)
        .expect("the nested initializer should retain a content-class row");
    resolved_references
        .push(ResolvedFileReference {
            source_file: content_row.source_file,
            path_syntax: content_row.path_syntax,
            class: content_row.class,
            outcome: ResolvedFileReferenceOutcome::Target(
                ResolvedFileReferenceTarget::ContentSource {
                    source: icon_file_id,
                },
            ),
        })
        .expect("fixture resolved rows should be unique");
    let content_source_targets = ContentSourceTargets::from_resolved_references(
        &resolved_references,
        &source_files,
        &mut string_table,
        &mut path_fork,
    )
    .expect("content targets should prepare");

    let prepared_syntax = prepare_header_syntax(
        &mut prepared_outputs,
        &mut string_table,
        &mut |source, diagnostic| {
            crate::compiler_frontend::compiler_messages::diagnostics::draft::validate_preparation_draft_spans(
                diagnostic, source,
            )
        },
        &mut path_fork,
    )
    .expect("nested header syntax should prepare");
    let headers = bind_module_headers(
        prepared_syntax,
        &external_package_registry,
        ExternalImportSourceResolutions::default(),
        &crate::compiler_frontend::public_interface::SourceProviderDependencySet::default(),
        None,
        &source_files,
        &mut string_table,
        &mut path_fork,
    )
    .expect("nested headers should bind");

    let sorted = resolve_module_dependencies(
        headers,
        &content_source_targets,
        &mut string_table,
        &mut path_fork,
    )
    .expect("a nested module-relative content reference must order through the resolved target");

    let icon_content_index = sorted_header_index(
        &sorted,
        "components/icon.mtf/content",
        &string_table,
        &path_fork,
    );
    let icon_declaration_index = sorted_header_index(
        &sorted,
        "components/@entry.moth/icon",
        &string_table,
        &path_fork,
    );

    assert!(
        icon_content_index < icon_declaration_index,
        "the nested module's content constant must sort before the declaration that folds it"
    );
}

#[test]
fn missing_content_target_defers_to_the_stage0_diagnostic_lane() {
    // A content occurrence whose Stage 0 outcome is not a settled content target (here: no
    // resolved row at all) defers in ordering instead of raising a second missing-target error,
    // so the resolved-reference lane keeps ownership of the user-facing diagnostic.
    let (headers, _content_source_targets, mut string_table, mut path_fork) =
        parse_module_headers_with_content_sources(
            &[("@entry.moth", "unused #= @docs/intro.mtf\n")],
            &[],
            &[],
            "@entry.moth",
        );

    let sorted = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("a missing content target must defer, not fail dependency sorting");

    assert!(
        sorted
            .headers
            .iter()
            .any(|header| header_name(header, &string_table, &path_fork) == "unused"),
        "the declaring shell must still sort; the missing target is diagnosed by Stage 0's lane"
    );
}

#[test]
fn qualified_template_content_cycle_reports_circular_dependency() {
    let (headers, content_source_targets, mut string_table, mut path_fork) =
        parse_module_headers_with_content_sources(
            &[
                ("@entry.moth", "unused #= 0\n"),
                ("settings.moth", "title #= @intro.mtf\n"),
            ],
            &[("intro.mtf", "# [@settings title]\n")],
            &[],
            "@entry.moth",
        );

    let failure = resolve_module_dependencies(
        headers,
        &content_source_targets,
        &mut string_table,
        &mut path_fork,
    )
    .expect_err("definition and template use must not form a cycle");
    let boundary = diagnosed_result(failure);
    assert!(
        diagnosed_reports(&boundary).iter().any(|(_, diagnostic)| {
            diagnostic.family_view::<CircularDependencyView>().is_some()
        }),
        "qualified template content and its source constant must report a cycle: {boundary:?}"
    );
}

#[test]
fn self_qualified_template_content_reports_circular_dependency() {
    let (headers, _content_source_targets, mut string_table, mut path_fork) =
        parse_module_headers_with_content_sources(
            &[],
            &[("intro.mtf", "# [@intro content]\n")],
            &[],
            "intro.mtf",
        );

    let failure = resolve_module_dependencies(
        headers,
        &ContentSourceTargets::empty(),
        &mut string_table,
        &mut path_fork,
    )
    .expect_err("a template must not select its own content");
    let boundary = diagnosed_result(failure);
    assert!(
        diagnosed_reports(&boundary).iter().any(|(_, diagnostic)| {
            diagnostic.family_view::<CircularDependencyView>().is_some()
        }),
        "self-qualified template content must report a cycle: {boundary:?}"
    );
}

#[test]
fn qualified_template_content_orders_after_its_selected_constant() {
    let (headers, content_source_targets, mut string_table, mut path_fork) =
        parse_module_headers_with_content_sources(
            &[
                ("@entry.moth", "unused #= 0\n"),
                (
                    "settings.moth",
                    "title #= \"Title\"\nfrom_file #= @intro.mtf\nfrom_qualified #= @intro content\n",
                ),
            ],
            &[("intro.mtf", "# [@settings title]\n")],
            &[],
            "@entry.moth",
        );

    let sorted = resolve_module_dependencies(
        headers,
        &content_source_targets,
        &mut string_table,
        &mut path_fork,
    )
    .expect("a non-cyclic qualified template chain must sort");

    let title_index =
        sorted_header_index(&sorted, "settings.moth/title", &string_table, &path_fork);
    let content_index =
        sorted_header_index(&sorted, "intro.mtf/content", &string_table, &path_fork);
    let from_file_index = sorted_header_index(
        &sorted,
        "settings.moth/from_file",
        &string_table,
        &path_fork,
    );
    let from_qualified_index = sorted_header_index(
        &sorted,
        "settings.moth/from_qualified",
        &string_table,
        &path_fork,
    );

    assert!(
        title_index < content_index,
        "the selected constant must sort before the template content that folds it"
    );
    assert!(
        content_index < from_file_index && content_index < from_qualified_index,
        "both the file value and the qualified selection must order after the same content header"
    );
}

#[test]
fn qualified_default_adds_declaration_hint_but_body_reference_does_not() {
    let entry_source = "body_only {  -> I32:\n    value = @helper answer\n    return value\n}\n\
        render {-> [I32]: return [if false:[@helper answer]]}\n\
        with_default {value I32 = @helper answer  -> I32:\n    return value\n}\n\
        with_callback {outer {inner {value I32 = @helper answer}}: }\n";
    let (headers, string_table, path_fork) = parse_module_headers(
        &[
            ("src/@entry.moth", entry_source),
            ("src/helper.moth", "answer #= 42\n"),
        ],
        "src/@entry.moth",
    );

    let header_named = |name: &str| {
        headers
            .headers
            .iter()
            .find(|header| header_name(header, &string_table, &path_fork) == name)
            .unwrap_or_else(|| panic!("expected one {name} header"))
    };
    let qualified_hint_count = |name: &str| {
        header_named(name)
            .local_ordering_hints
            .iter()
            .filter(|hint| hint.origin() == LocalDeclarationOrderingHintOrigin::QualifiedReference)
            .count()
    };

    assert_eq!(
        qualified_hint_count("body_only"),
        0,
        "a runtime body occurrence must not add a Stage 3 declaration-ordering edge"
    );
    assert_eq!(qualified_hint_count("render"), 0);
    assert_eq!(
        qualified_hint_count("with_default"),
        1,
        "a const-required parameter default must add its qualified-reference edge"
    );

    assert_eq!(
        qualified_hint_count("with_callback"),
        1,
        "a nested callback default owns the same ordering edge"
    );

    let occurrences: Vec<_> = headers
        .module_symbols
        .qualified_references_by_source
        .values()
        .flatten()
        .collect();
    assert_eq!(
        occurrences.len(),
        4,
        "both bodies and both defaults each retain one authored occurrence"
    );
    assert_eq!(
        occurrences
            .iter()
            .filter(|occurrence| {
                occurrence.demand
                    != crate::compiler_frontend::headers::qualified_references::HeaderExpressionDemand::Runtime
            })
            .count(),
        2,
        "both ordinary and nested callback defaults are const-required"
    );
    assert_eq!(
        occurrences
            .iter()
            .filter(|occurrence| {
                occurrence.demand
                    == crate::compiler_frontend::headers::qualified_references::HeaderExpressionDemand::Runtime
            })
            .count(),
        2,
        "runtime body occurrences stay Stage 0 provider facts only"
    );
}

#[test]
fn bare_struct_field_defaults_do_not_order_the_whole_nominal() {
    for field in [
        "value I32 = origin",
        "callback {nested {value I32 = origin}}",
    ] {
        let record = format!("@values origin\nEditor = ({field})\n");
        let (headers, mut strings, mut paths) = parse_module_headers(
            &[
                ("src/@entry.moth", "@record Editor\n"),
                ("src/record.moth", &record),
                (
                    "src/values.moth",
                    "@record Editor\nread_editor #{editor Editor -> I32: return 1}\norigin #= read_editor()\n",
                ),
            ],
            "src/@entry.moth",
        );
        let sorted = resolve_module_dependencies(
            headers,
            &ContentSourceTargets::empty(),
            &mut strings,
            &mut paths,
        )
        .expect("the nominal and signature must resolve before the field default");
        let index = |name| {
            sorted
                .headers
                .iter()
                .position(|header| header_name(header, &strings, &paths) == name)
                .unwrap_or_else(|| panic!("expected {name} among sorted declarations"))
        };
        assert!(index("Editor") < index("origin"), "{field}");
    }
}

#[test]
fn declaration_schedule_activation_covers_all_triggers() {
    for (source, expects_schedule) in [
        ("plain {x I32 -> I32: return x}\n", false),
        ("helper #{x I32 -> I32: return x}\n", true),
        ("Box = (n I32 = 1)\n", true),
        ("cap #I32 = 4\nBuf = (items [cap I32])\n", true),
        ("cap #I32 = 4\nRow as [cap I32]\n", true),
    ] {
        let (headers, mut strings, mut paths) =
            parse_module_headers(&[("src/@entry.moth", source)], "src/@entry.moth");
        let sorted = resolve_module_dependencies(
            headers,
            &ContentSourceTargets::empty(),
            &mut strings,
            &mut paths,
        )
        .expect("dependency resolution should succeed");
        assert_eq!(
            sorted
                .module_symbols
                .const_declaration_prerequisites
                .is_some(),
            expects_schedule,
            "{source}"
        );
    }
}
