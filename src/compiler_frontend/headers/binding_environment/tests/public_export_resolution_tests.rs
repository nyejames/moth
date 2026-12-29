//! Tests for public export boundary resolution.
//!
//! WHAT: covers module-root-relative effective path derivation for direct-selection dependencies.
//! WHY: the boundary owner must classify same-module dependencies from nested module roots as
//! `NotAPublicExportBoundary` so they fall through to direct source resolution, while
//! cross-module dependencies must still resolve through the target module's public surface.

use super::*;
use crate::compiler_frontend::headers::module_symbols::{
    ModuleRootBoundary, PublicExportEntry, PublicExportTarget,
};
use crate::compiler_frontend::source::SourceId;
use crate::compiler_frontend::symbols::identity::{DependencySelectionId, DependencyShellId};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use rustc_hash::{FxHashMap, FxHashSet};

fn intern_path(
    components: &[&str],
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> PathId {
    path_fork
        .try_intern_components(
            &components
                .iter()
                .map(|component| string_table.intern(component))
                .collect::<Vec<_>>(),
        )
        .expect("test path fits")
}

fn empty_exports_for_roots(roots: &[PathId]) -> FxHashMap<PathId, FxHashSet<PublicExportEntry>> {
    let mut map = FxHashMap::default();
    for root in roots {
        map.entry(*root).or_default();
    }
    map
}

/// A nested module root depending on its own ordinary implementation file via a canonical
/// module-root-relative path must be classified as same-module.
#[test]
fn nested_module_root_same_module_dependency_bypasses_public_surface() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();

    let entry_root = intern_path(&["entry-root"], &mut string_table, &mut path_fork);
    let helper_root = intern_path(&["helper-root"], &mut string_table, &mut path_fork);
    let helper_mod_file = intern_path(&["helper", "@mod.moth"], &mut string_table, &mut path_fork);
    let consumer_file = helper_mod_file;

    let mut file_module_membership = FxHashMap::default();
    file_module_membership.insert(helper_mod_file, helper_root);
    file_module_membership.insert(entry_root, entry_root);

    let boundaries = vec![ModuleRootBoundary {
        dependency_prefix: intern_path(&["helper"], &mut string_table, &mut path_fork),
        module_root: helper_root,
        root_file: helper_mod_file,
        surface: crate::compiler_frontend::semantic_identity::ModuleRootRole::Normal,
    }];

    let module_root_public_exports =
        empty_exports_for_roots(std::slice::from_ref(&helper_mod_file));

    let mut input = PublicExportResolutionInput {
        consumer_file: &consumer_file,
        header_path: &intern_path(&["impl", "helper"], &mut string_table, &mut path_fork),
        source_package_public_exports: &FxHashMap::default(),
        file_package_membership: &FxHashMap::default(),
        module_root_public_exports: &module_root_public_exports,
        file_module_membership: &file_module_membership,
        module_root_boundaries: &boundaries,
        string_table: &string_table,
        path_fork: &mut path_fork,
    };

    let result = resolve_public_export_boundary(&mut input)
        .expect("test boundary path interns within the test path table");
    assert!(
        matches!(
            result,
            Some(PublicExportLookupResult::NotAPublicExportBoundary(_))
        ),
        "nested module root depending on its own file should bypass the public surface"
    );
}

/// A nested-route export must not answer a root-level public name lookup.
#[test]
fn nested_route_entry_is_not_a_root_public_name() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();

    let entry_root = intern_path(&["entry-root"], &mut string_table, &mut path_fork);
    let child_root = intern_path(&["child-root"], &mut string_table, &mut path_fork);
    let child_mod_file = intern_path(&["child", "@mod.moth"], &mut string_table, &mut path_fork);
    let page_file = intern_path(&["page.moth"], &mut string_table, &mut path_fork);
    let hidden_source = intern_path(&["hidden"], &mut string_table, &mut path_fork);
    let forms_route = intern_path(&["forms"], &mut string_table, &mut path_fork);

    let mut file_module_membership = FxHashMap::default();
    file_module_membership.insert(page_file, entry_root);
    file_module_membership.insert(child_mod_file, child_root);

    let boundaries = vec![ModuleRootBoundary {
        dependency_prefix: intern_path(&["child"], &mut string_table, &mut path_fork),
        module_root: child_root,
        root_file: child_mod_file,
        surface: crate::compiler_frontend::semantic_identity::ModuleRootRole::Normal,
    }];
    let hidden_name = string_table.intern("hidden");
    let mut module_root_public_exports = empty_exports_for_roots(&[child_mod_file]);
    module_root_public_exports
        .get_mut(&child_mod_file)
        .expect("the child root export map should exist")
        .insert(PublicExportEntry {
            route: Some(forms_route),
            export_name: hidden_name,
            target: PublicExportTarget::SourceDeclaration {
                path: hidden_source,
            },
        });

    let mut input = PublicExportResolutionInput {
        consumer_file: &page_file,
        header_path: &intern_path(&["child", "hidden"], &mut string_table, &mut path_fork),
        source_package_public_exports: &FxHashMap::default(),
        file_package_membership: &FxHashMap::default(),
        module_root_public_exports: &module_root_public_exports,
        file_module_membership: &file_module_membership,
        module_root_boundaries: &boundaries,
        string_table: &string_table,
        path_fork: &mut path_fork,
    };

    let result = resolve_public_export_boundary(&mut input)
        .expect("test boundary path interns within the test path table");
    assert!(
        matches!(
            result,
            Some(PublicExportLookupResult::NotExported {
                public_surface_type: PublicExportSurfaceType::ModuleRoot,
                ..
            })
        ),
        "a nested-route entry must not resolve as a root public name"
    );
}

/// An entry-root consumer targeting a child module must resolve through that child's
/// public surface, not bypass it.
#[test]
fn cross_module_child_dependency_resolves_through_public_surface() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();

    let entry_root = intern_path(&["entry-root"], &mut string_table, &mut path_fork);
    let child_root = intern_path(&["child-root"], &mut string_table, &mut path_fork);
    let child_mod_file = intern_path(&["child", "@mod.moth"], &mut string_table, &mut path_fork);
    let page_file = intern_path(&["page.moth"], &mut string_table, &mut path_fork);

    let mut file_module_membership = FxHashMap::default();
    file_module_membership.insert(page_file, entry_root);
    file_module_membership.insert(child_mod_file, child_root);

    let boundaries = vec![ModuleRootBoundary {
        dependency_prefix: intern_path(&["child"], &mut string_table, &mut path_fork),
        module_root: child_root,
        root_file: child_mod_file,
        surface: crate::compiler_frontend::semantic_identity::ModuleRootRole::Normal,
    }];

    let greet_name = string_table.intern("greet");
    let greet_source = intern_path(&["child", "greet.moth"], &mut string_table, &mut path_fork);
    let mut child_exports = FxHashSet::default();
    child_exports.insert(PublicExportEntry {
        route: None,
        export_name: greet_name,
        target: PublicExportTarget::SourceDeclaration { path: greet_source },
    });

    let mut module_root_public_exports = FxHashMap::default();
    module_root_public_exports.insert(child_mod_file, child_exports);

    let mut input = PublicExportResolutionInput {
        consumer_file: &page_file,
        header_path: &intern_path(&["child", "greet"], &mut string_table, &mut path_fork),
        source_package_public_exports: &FxHashMap::default(),
        file_package_membership: &FxHashMap::default(),
        module_root_public_exports: &module_root_public_exports,
        file_module_membership: &file_module_membership,
        module_root_boundaries: &boundaries,
        string_table: &string_table,
        path_fork: &mut path_fork,
    };

    let result = resolve_public_export_boundary(&mut input)
        .expect("test boundary path interns within the test path table");
    assert!(
        matches!(result, Some(PublicExportLookupResult::ExportedSource { ref path, .. }) if path == &greet_source),
        "cross-module child dependency should resolve through the child public surface"
    );
}

/// A cross-module dependency requesting a symbol not exported by the child's public surface
/// must be rejected with `NotExported`.
#[test]
fn cross_module_child_dependency_missing_symbol_is_not_exported() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();

    let entry_root = intern_path(&["entry-root"], &mut string_table, &mut path_fork);
    let child_root = intern_path(&["child-root"], &mut string_table, &mut path_fork);
    let child_mod_file = intern_path(&["child", "@mod.moth"], &mut string_table, &mut path_fork);
    let page_file = intern_path(&["page.moth"], &mut string_table, &mut path_fork);

    let mut file_module_membership = FxHashMap::default();
    file_module_membership.insert(page_file, entry_root);
    file_module_membership.insert(child_mod_file, child_root);

    let boundaries = vec![ModuleRootBoundary {
        dependency_prefix: intern_path(&["child"], &mut string_table, &mut path_fork),
        module_root: child_root,
        root_file: child_mod_file,
        surface: crate::compiler_frontend::semantic_identity::ModuleRootRole::Normal,
    }];

    let module_root_public_exports = empty_exports_for_roots(&[child_mod_file]);

    let mut input = PublicExportResolutionInput {
        consumer_file: &page_file,
        header_path: &intern_path(&["child", "private"], &mut string_table, &mut path_fork),
        source_package_public_exports: &FxHashMap::default(),
        file_package_membership: &FxHashMap::default(),
        module_root_public_exports: &module_root_public_exports,
        file_module_membership: &file_module_membership,
        module_root_boundaries: &boundaries,
        string_table: &string_table,
        path_fork: &mut path_fork,
    };

    let result = resolve_public_export_boundary(&mut input)
        .expect("test boundary path interns within the test path table");
    assert!(
        matches!(result, Some(PublicExportLookupResult::NotExported { .. })),
        "cross-module dependency of a non-exported symbol should be rejected"
    );
}

#[test]
fn cross_module_provider_selection_preserves_shell_name_and_diagnostic_path() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();

    let entry_root = intern_path(&["entry-root"], &mut string_table, &mut path_fork);
    let child_root = intern_path(&["child-root"], &mut string_table, &mut path_fork);
    let child_mod_file = intern_path(&["child", "@mod.moth"], &mut string_table, &mut path_fork);
    let page_file = intern_path(&["page.moth"], &mut string_table, &mut path_fork);
    let export_name = string_table.intern("public_name");
    let source_name = string_table.intern("provider_name");
    let diagnostic_path = intern_path(
        &["child", "provider_name"],
        &mut string_table,
        &mut path_fork,
    );
    let selection =
        DependencySelectionId::new(DependencyShellId::new(SourceId::from_index(4), 9), 3);

    let mut file_module_membership = FxHashMap::default();
    file_module_membership.insert(page_file, entry_root);
    file_module_membership.insert(child_mod_file, child_root);

    let boundaries = vec![ModuleRootBoundary {
        dependency_prefix: intern_path(&["child"], &mut string_table, &mut path_fork),
        module_root: child_root,
        root_file: child_mod_file,
        surface: crate::compiler_frontend::semantic_identity::ModuleRootRole::Normal,
    }];

    let mut child_exports = FxHashSet::default();
    child_exports.insert(PublicExportEntry {
        route: None,
        export_name,
        target: PublicExportTarget::ProviderSelection {
            selection,
            source_name,
            diagnostic_path,
        },
    });
    let mut module_root_public_exports = FxHashMap::default();
    module_root_public_exports.insert(child_mod_file, child_exports);

    let header_path = intern_path(&["child", "public_name"], &mut string_table, &mut path_fork);
    let mut input = PublicExportResolutionInput {
        consumer_file: &page_file,
        header_path: &header_path,
        source_package_public_exports: &FxHashMap::default(),
        file_package_membership: &FxHashMap::default(),
        module_root_public_exports: &module_root_public_exports,
        file_module_membership: &file_module_membership,
        module_root_boundaries: &boundaries,
        string_table: &string_table,
        path_fork: &mut path_fork,
    };

    let result = resolve_public_export_boundary(&mut input)
        .expect("test boundary path interns within the test path table");
    assert!(matches!(
        result,
        Some(PublicExportLookupResult::ExportedProviderSelection {
            selection: result_selection,
            source_name: result_source_name,
            diagnostic_path: result_diagnostic_path,
            local_path,
        }) if result_selection == selection
            && local_path == header_path
            && result_source_name == source_name
            && result_diagnostic_path == diagnostic_path
    ));
}

/// A deeply nested source-package module root depending on its own ordinary file with a
/// multi-component canonical path must be classified as same-module.
#[test]
fn source_package_nested_module_root_same_module_dependency_bypasses_public_surface() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();

    let entry_root = intern_path(&["entry-root"], &mut string_table, &mut path_fork);
    let utils_root = intern_path(&["lib", "utils-root"], &mut string_table, &mut path_fork);
    let utils_mod_file = intern_path(
        &["lib", "utils", "@mod.moth"],
        &mut string_table,
        &mut path_fork,
    );

    let mut file_module_membership = FxHashMap::default();
    file_module_membership.insert(utils_mod_file, utils_root);
    file_module_membership.insert(entry_root, entry_root);

    let boundaries = vec![ModuleRootBoundary {
        dependency_prefix: intern_path(&["lib", "utils"], &mut string_table, &mut path_fork),
        module_root: utils_root,
        root_file: utils_mod_file,
        surface: crate::compiler_frontend::semantic_identity::ModuleRootRole::Normal,
    }];

    let module_root_public_exports = empty_exports_for_roots(&[utils_mod_file]);

    let mut input = PublicExportResolutionInput {
        consumer_file: &utils_mod_file,
        header_path: &intern_path(
            &["internal", "empty_values"],
            &mut string_table,
            &mut path_fork,
        ),
        source_package_public_exports: &FxHashMap::default(),
        file_package_membership: &FxHashMap::default(),
        module_root_public_exports: &module_root_public_exports,
        file_module_membership: &file_module_membership,
        module_root_boundaries: &boundaries,
        string_table: &string_table,
        path_fork: &mut path_fork,
    };

    let result = resolve_public_export_boundary(&mut input)
        .expect("test boundary path interns within the test path table");
    assert!(
        matches!(
            result,
            Some(PublicExportLookupResult::NotAPublicExportBoundary(_))
        ),
        "source-package nested module root depending on its own file should bypass the public surface"
    );
}

/// A consumer with no module root membership should still produce a sensible result
/// rather than panicking.
#[test]
fn consumer_without_module_membership_uses_empty_prefix() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();

    let child_root = intern_path(&["child-root"], &mut string_table, &mut path_fork);
    let child_mod_file = intern_path(&["child", "@mod.moth"], &mut string_table, &mut path_fork);
    let unknown_consumer = intern_path(&["unknown.moth"], &mut string_table, &mut path_fork);

    let boundaries = vec![ModuleRootBoundary {
        dependency_prefix: intern_path(&["child"], &mut string_table, &mut path_fork),
        module_root: child_root,
        root_file: child_mod_file,
        surface: crate::compiler_frontend::semantic_identity::ModuleRootRole::Normal,
    }];

    let module_root_public_exports = empty_exports_for_roots(&[child_mod_file]);

    let mut input = PublicExportResolutionInput {
        consumer_file: &unknown_consumer,
        header_path: &intern_path(&["child", "greet"], &mut string_table, &mut path_fork),
        source_package_public_exports: &FxHashMap::default(),
        file_package_membership: &FxHashMap::default(),
        module_root_public_exports: &module_root_public_exports,
        file_module_membership: &FxHashMap::default(),
        module_root_boundaries: &boundaries,
        string_table: &string_table,
        path_fork: &mut path_fork,
    };

    let result = resolve_public_export_boundary(&mut input)
        .expect("test boundary path interns within the test path table");
    assert!(
        matches!(result, Some(PublicExportLookupResult::NotExported { .. })),
        "unknown consumer targeting a child module should see NotExported for a missing symbol"
    );
}

/// A multi-component builder prefix such as `builder/web/site` owns exactly its public symbols. A
/// first-component-only lookup would miss the package or treat `site` as the symbol.
#[test]
fn nested_source_package_prefix_resolves_only_direct_public_symbols() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();

    let page_file = intern_path(&["page.moth"], &mut string_table, &mut path_fork);
    let root_name = string_table.intern("root");
    let root_source = intern_path(
        &["builder", "web", "site", "@mod.moth"],
        &mut string_table,
        &mut path_fork,
    );
    let mut package_exports = FxHashMap::default();
    package_exports.insert(
        "builder/web/site".to_owned(),
        FxHashSet::from_iter([PublicExportEntry {
            route: None,
            export_name: root_name,
            target: PublicExportTarget::SourceDeclaration { path: root_source },
        }]),
    );

    for (components, exported) in [
        (&["builder", "web", "site", "root"][..], true),
        (&["builder", "web", "site", "private", "root"][..], false),
    ] {
        let header_path = intern_path(components, &mut string_table, &mut path_fork);
        let mut input = PublicExportResolutionInput {
            consumer_file: &page_file,
            header_path: &header_path,
            source_package_public_exports: &package_exports,
            file_package_membership: &FxHashMap::default(),
            module_root_public_exports: &FxHashMap::default(),
            file_module_membership: &FxHashMap::default(),
            module_root_boundaries: &[],
            string_table: &string_table,
            path_fork: &mut path_fork,
        };

        let result = resolve_public_export_boundary(&mut input)
            .expect("test boundary path interns within the test path table");
        if exported {
            assert!(
                matches!(result, Some(PublicExportLookupResult::ExportedSource { ref path, .. }) if path == &root_source),
                "{components:?}"
            );
        } else {
            assert!(
                matches!(result, Some(PublicExportLookupResult::NotExported { .. })),
                "{components:?}"
            );
        }
    }
}
