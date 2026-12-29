use super::*;
use crate::compiler_frontend::builtins::casts::conventions::Conversions;
use crate::compiler_frontend::tests::parse_support::parse_single_file_ast_build_result;

#[test]
fn a_nested_module_cannot_use_or_attach_package_private_methods() {
    let mut paths = PathInternerFork::empty();
    let mut strings = StringTable::new();
    let mut path = |text| paths.try_intern_portable_path(text, &mut strings).unwrap();
    let package = path("lib/@package.moth");
    let owner = path("lib/types.moth");
    let sibling = path("lib/methods.moth");
    let nested_root = path("lib/nested");
    let nested = path("lib/nested/methods.moth");
    let nominal = path("lib/types.moth/Label");
    let name = strings.intern("describe");

    let mut symbols = ModuleSymbols::empty();
    symbols
        .source_package_root_files
        .insert("lib".to_owned(), package);
    for (source, module) in [(owner, package), (sibling, package), (nested, nested_root)] {
        symbols
            .file_roles_by_source
            .insert(source, FileRole::Normal);
        symbols.file_module_membership.insert(source, module);
        symbols
            .file_package_membership
            .insert(source, "lib".to_owned());
    }
    symbols.receiver_method_paths.insert(sibling);
    let access = AuthoredReceiverAccess::from_symbols(&symbols);
    let receiver = ReceiverKey::Custom(nominal);
    let owners = FxHashMap::from_iter([(nominal, owner)]);

    assert!(access.allows_source_method(Some(owner), sibling, &receiver, name));
    assert!(!access.allows_source_method(Some(nested), sibling, &receiver, name));
    assert_eq!(
        access
            .validate_attachment_owner(&receiver, sibling, &owners, None)
            .ok(),
        Some(owner),
    );
    assert!(
        access
            .validate_attachment_owner(&receiver, nested, &owners, None)
            .is_err()
    );
}

#[test]
fn private_cast_and_bound_proofs_are_not_reused_across_authored_sources() {
    use crate::compiler_frontend::ast::generic_bounds::{
        BoundDemand, BoundEvidenceSelection, BoundLookup, select_bound,
    };
    use crate::compiler_frontend::headers::parse_file_headers::FileRole;
    use crate::compiler_frontend::semantic_identity::ModuleRootRole;

    let (build, mut paths, mut strings) = parse_single_file_ast_build_result(
        "\
Label = (text String)

to_string {this Label -> String:
    return this.text
}
",
    )
    .expect("the owner may author its private conversion");
    let declarations = build
        .materialisation_context
        .as_ref()
        .expect("retained method catalogue")
        .context();
    let types = &build.ast.type_environment;
    let cast_trait = declarations
        .trait_environment
        .core_trait_id_for_static_name("CASTABLE_TO_STRING")
        .expect("core cast trait");
    let label = strings.existing("Label").expect("nominal spelling");
    let receiver = declarations
        .nominal_type_ids_by_path
        .iter()
        .find_map(|(path, &id)| (paths.component(*path) == Some(label)).then_some(id))
        .expect("Label nominal");
    let receiver_key = types
        .receiver_key_for_type_id(receiver)
        .expect("Label receiver");
    let name = strings.existing("to_string").expect("method spelling");
    let method = declarations
        .receiver_methods
        .value_carried(&receiver_key, name)
        .expect("private method");
    let owner = method.source_file;
    let foreign = paths
        .try_intern_portable_path("foreign.moth", &mut strings)
        .unwrap();
    let mut symbols = ModuleSymbols::empty();
    symbols.file_roles_by_source.insert(
        owner,
        FileRole::ReachedApiFacadeRoot(ModuleRootRole::Normal),
    );
    symbols
        .file_roles_by_source
        .insert(foreign, FileRole::ActiveEntryRoot);
    symbols.file_module_membership.insert(owner, owner);
    symbols.receiver_method_paths.insert(method.function_path);

    for order in [[owner, foreign], [foreign, owner]] {
        let mut catalogue = (*declarations.receiver_methods).clone();
        catalogue.authored_access = Rc::new(AuthoredReceiverAccess::from_symbols(&symbols));
        for source in order {
            let lookup = BoundLookup::declarations(
                &declarations.trait_evidence_environment,
                &catalogue,
                &paths,
                &declarations.generic_function_templates_by_path,
                None,
            )
            .with_source(Some(source));
            let demand = select_bound(
                receiver,
                cast_trait,
                types,
                &declarations.trait_environment,
                lookup,
                &strings,
                BoundDemand::Function {
                    name: None,
                    parameter: label,
                    span: None,
                },
            );
            let cast = Conversions {
                types,
                traits: &declarations.trait_environment,
                lookup,
                strings: &strings,
            }
            .select(receiver, BuiltinCastTarget::String, None, None);
            if source == owner {
                assert!(
                    matches!(demand, Ok(Some(BoundEvidenceSelection::Matched { target_type_id, trait_id }))
                    if target_type_id == receiver && trait_id == cast_trait)
                );
                assert_eq!(
                    cast.expect("owner can cast")
                        .expect("source conversion")
                        .method_path,
                    method.function_path
                );
            } else {
                assert!(
                    demand.is_err(),
                    "the same proof must not be available to another author"
                );
                assert!(
                    cast.is_err(),
                    "the same private conversion must not be available outside its owner"
                );
            }
        }
    }
}
