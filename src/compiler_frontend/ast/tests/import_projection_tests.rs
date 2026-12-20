//! Hidden-invariant tests for consumer-local imported nominal projection.

use super::environment::builder::imported_nominal_path;
use crate::builder_surface::PackageOrigin;
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
use crate::compiler_frontend::datatypes::definitions::CustomTypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::NominalTypeId;
use crate::compiler_frontend::semantic_identity::{
    CustomTypeMemberRouteSegment, ExactPackageBuild, ModuleRootRole, OriginTypeCategory,
    OriginTypeId, StableModuleOriginIdentity, StablePackageIdentity,
};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use moth_lexical::identifier::is_identifier;

#[test]
fn imported_nominal_paths_preserve_package_origin_and_root_role() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut scratch = Vec::new();
    let project_normal = origin(
        StablePackageIdentity::source_package(PackageOrigin::ProjectLocal, "shared"),
        ModuleRootRole::Normal,
    );
    let project_support = origin(
        StablePackageIdentity::source_package(PackageOrigin::ProjectLocal, "shared"),
        ModuleRootRole::Support,
    );
    let builder_normal = origin(
        StablePackageIdentity::source_package(PackageOrigin::Builder, "shared"),
        ModuleRootRole::Normal,
    );

    let normal_path = imported_nominal_path(&project_normal, &mut string_table, &mut path_fork)
        .expect("an empty path fork interns a short imported nominal path");
    let support_path = imported_nominal_path(&project_support, &mut string_table, &mut path_fork)
        .expect("an empty path fork interns a short imported nominal path");
    let builder_path = imported_nominal_path(&builder_normal, &mut string_table, &mut path_fork)
        .expect("an empty path fork interns a short imported nominal path");

    assert_eq!(
        path_fork.render_portable(normal_path, &string_table, &mut scratch),
        "<imported>/project/shared/normal/cards/<type>/Card"
    );
    assert_eq!(
        path_fork.render_portable(support_path, &string_table, &mut scratch),
        "<imported>/project/shared/support/cards/<type>/Card"
    );
    assert_eq!(
        path_fork.render_portable(builder_path, &string_table, &mut scratch),
        "<imported>/builder/shared/normal/cards/<type>/Card"
    );

    let mut formerly_colliding_authored_path = path_fork
        .try_intern_portable_path("__imported", &mut string_table)
        .expect("test path fits");
    for component in ["project", "shared", "normal", "cards", "Card"] {
        formerly_colliding_authored_path = path_fork
            .try_intern_child(
                formerly_colliding_authored_path,
                string_table.intern(component),
            )
            .expect("test path fits");
    }
    assert_ne!(normal_path, formerly_colliding_authored_path);
    assert!(!is_identifier("<imported>"));

    let mut type_environment = TypeEnvironment::new();
    let normal_type_id = register_struct(&mut type_environment, normal_path);
    let support_type_id = register_struct(&mut type_environment, support_path);
    let builder_type_id = register_struct(&mut type_environment, builder_path);
    for (origin, type_id) in [
        (project_normal, normal_type_id),
        (project_support, support_type_id),
        (builder_normal, builder_type_id),
    ] {
        let identity = CanonicalTypeIdentity::SourceNominal(origin);
        type_environment
            .register_canonical_identity(identity.clone(), type_id)
            .expect("distinct stable origins should register independently");
        assert_eq!(
            type_environment.canonical_identity_for_type_id(type_id),
            Some(&identity)
        );
    }
}

#[test]
fn imported_nominal_paths_separate_labelled_package_builds() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut type_environment = TypeEnvironment::new();
    let mut project_build = |build| {
        let package = StablePackageIdentity::external_package(
            "cards".to_owned(),
            ExactPackageBuild::parse(build).unwrap(),
        );
        let origin = origin(package, ModuleRootRole::Support);
        let path = imported_nominal_path(&origin, &mut string_table, &mut path_fork).unwrap();
        let type_id = register_struct(&mut type_environment, path);
        type_environment
            .register_canonical_identity(CanonicalTypeIdentity::SourceNominal(origin), type_id)
            .expect("each exact build owns its canonical nominal type");
        (path, type_id)
    };
    let (release_path, release_type) = project_build("2027.2");
    let (debug_path, debug_type) = project_build("2027.2-debug");

    assert_ne!(release_path, debug_path);
    assert_ne!(release_type, debug_type);
}

#[test]
fn imported_hidden_member_paths_preserve_the_declaring_route() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut scratch = Vec::new();
    let root = origin(
        StablePackageIdentity::source_package(PackageOrigin::ProjectLocal, "shared"),
        ModuleRootRole::Normal,
    );
    let common = root.with_member(CustomTypeMemberRouteSegment::CommonField("details".into()));
    let nested = common.with_member(CustomTypeMemberRouteSegment::CommonField("size".into()));
    let first = root.with_member(CustomTypeMemberRouteSegment::VariantField {
        variant: "First".into(),
        field: "details".into(),
    });
    let second = root.with_member(CustomTypeMemberRouteSegment::VariantField {
        variant: "Second".into(),
        field: "details".into(),
    });
    let nested_module = OriginTypeId::new(
        StableModuleOriginIdentity::from_portable_path(
            root.module_origin().package().clone(),
            "cards/Card".into(),
            ModuleRootRole::Normal,
        ),
        "子".into(),
        OriginTypeCategory::Custom,
    );
    let child = root.with_member(CustomTypeMemberRouteSegment::CommonField("子".into()));
    assert_ne!(
        imported_nominal_path(&child, &mut string_table, &mut path_fork).unwrap(),
        imported_nominal_path(&nested_module, &mut string_table, &mut path_fork).unwrap(),
    );
    let uncased_common = root
        .with_member(CustomTypeMemberRouteSegment::CommonField("亜".into()))
        .with_member(CustomTypeMemberRouteSegment::CommonField("子".into()));
    let uncased_variant = root.with_member(CustomTypeMemberRouteSegment::VariantField {
        variant: "亜".into(),
        field: "子".into(),
    });

    let root_path = imported_nominal_path(&root, &mut string_table, &mut path_fork).unwrap();
    let common_path = imported_nominal_path(&common, &mut string_table, &mut path_fork).unwrap();
    let nested_path = imported_nominal_path(&nested, &mut string_table, &mut path_fork).unwrap();
    let first_path = imported_nominal_path(&first, &mut string_table, &mut path_fork).unwrap();
    let second_path = imported_nominal_path(&second, &mut string_table, &mut path_fork).unwrap();

    assert_eq!(
        path_fork.render_portable(nested_path, &string_table, &mut scratch),
        "<imported>/project/shared/normal/cards/<type>/Card/details/size",
    );
    assert_eq!(
        path_fork.render_portable(first_path, &string_table, &mut scratch),
        "<imported>/project/shared/normal/cards/<type>/Card/::/First/details",
    );
    assert_ne!(root_path, common_path);
    assert_ne!(common_path, first_path);
    assert_ne!(first_path, second_path);
    assert_ne!(
        imported_nominal_path(&uncased_common, &mut string_table, &mut path_fork).unwrap(),
        imported_nominal_path(&uncased_variant, &mut string_table, &mut path_fork).unwrap(),
    );
}

fn origin(package: StablePackageIdentity, role: ModuleRootRole) -> OriginTypeId {
    OriginTypeId::new(
        StableModuleOriginIdentity::from_portable_path(package, "cards".to_owned(), role),
        "Card".to_owned(),
        OriginTypeCategory::Custom,
    )
}

fn register_struct(
    type_environment: &mut TypeEnvironment,
    path: PathId,
) -> crate::compiler_frontend::datatypes::ids::TypeId {
    type_environment
        .register_nominal_custom(CustomTypeDefinition {
            id: NominalTypeId(0),
            path,
            fields: Box::new([]),
            generic_parameters: None,
            variants: Box::new([]),
        })
        .1
}
