//! Builder definition registration tests.
//!
//! WHAT: checks that the public definition helpers register source and host packages through the
//! existing registries and reject invalid registrations at `finish`.
//! WHY: `finish` is the only path from builder-authored descriptions into compiler-owned
//! registries, so every rejection must happen there rather than during a later build.

use crate::builder::{
    BuilderDefinition, EntryDestination, EntryType, ErrorKind, HostPackage, SourcePackage,
};
use crate::builder_surface::PackageOrigin;
use crate::compiler_frontend::external_packages::{
    ExternalAbiType, ExternalAccessKind, ExternalSignatureType,
};
use crate::host::{HostFunction, HostType};
use moth_lexical::numeric::fixed_scalar::FixedScalar;

fn package_dir() -> tempfile::TempDir {
    tempfile::tempdir().expect("should create package directory")
}

fn invalid_definition_message(
    case: &str,
    result: Result<BuilderDefinition, crate::builder::Error>,
) -> String {
    let error = result.expect_err(&format!("{case}: definition should be rejected"));
    assert_eq!(error.kind(), ErrorKind::InvalidDefinition, "{case}");
    error.to_string()
}

#[test]
fn finish_rejects_unaddressable_or_repeated_destinations_and_unknown_packages() {
    let draft = || BuilderDefinition::new("game");
    for name in ["_", "if", "two words"] {
        let message = invalid_definition_message(
            name,
            draft()
                .entry_destination(name, EntryDestination::collected_text())
                .finish(),
        );
        assert!(message.contains(&format!("{name:?}")), "{message}");
    }

    let repeated = invalid_definition_message(
        "two contracts for the same name",
        draft()
            .entry_destination("title", EntryDestination::collected_text())
            .entry_destination("title", EntryDestination::value(EntryType::Bool))
            .finish(),
    );
    assert!(
        repeated.contains("title") && repeated.contains("more than once"),
        "{repeated}"
    );

    let package = "@builder/game/ui";
    let missing = invalid_definition_message(
        "a host package cannot supply a source type",
        draft()
            .host_package(HostPackage::new(package))
            .entry_destination(
                "messages",
                EntryDestination::sequence(EntryType::exported(package, "Message").unwrap()),
            )
            .finish(),
    );
    assert!(
        missing.contains(package) && missing.contains("does not ship"),
        "{missing}"
    );

    let root = package_dir();
    for export in [
        "Bad Name",
        "Config",
        "String",
        "Dec3",
        "NOT_FAIL",
        "message",
        "Message_Type",
        "Error",
        "File",
    ] {
        let invalid = invalid_definition_message(
            "a receiver needs a publishable type name",
            draft()
                .source_package(SourcePackage::new(package).from_dir(root.path()))
                .entry_destination(
                    "message",
                    EntryDestination::value(EntryType::exported(package, export).unwrap()),
                )
                .finish(),
        );
        assert!(invalid.contains(export), "{invalid}");
    }
    draft()
        .entry_destination("String", EntryDestination::collected_text())
        .finish()
        .expect("an insert key is not a declaration");
}

#[test]
fn finish_registers_source_and_host_packages_with_builder_provenance() {
    let ui_dir = package_dir();
    let definition = BuilderDefinition::new("game")
        .source_package(SourcePackage::new("@builder/game/ui").from_dir(ui_dir.path()))
        .host_package(
            HostPackage::new("@builder/game/platform").function(
                HostFunction::new("parse_count")
                    .parameter(HostType::String)
                    .parameter(HostType::U8)
                    .returns(HostType::U32)
                    .fallible(),
            ),
        )
        .finish()
        .expect("definition should finish");

    assert_eq!(definition.identity(), "game");
    let surface = definition.surface();

    let source_root = surface
        .source_packages
        .get_root("builder/game/ui")
        .expect("source package should register by its prefix");
    assert_eq!(source_root.metadata.origin, PackageOrigin::Builder);

    let package = surface
        .binding_packages
        .get_package("@builder/game/platform")
        .expect("host package should register");
    assert_eq!(package.metadata.origin, PackageOrigin::Builder);
    assert_eq!(
        package.metadata.backing,
        crate::builder_surface::PackageBacking::HostBinding,
        "an SDK host package is implemented by the native host, not a backend"
    );
    let core_package = surface
        .binding_packages
        .get_package("@core/io")
        .expect("the mandatory Core bindings should register");
    assert_eq!(
        core_package.metadata.backing,
        crate::builder_surface::PackageBacking::ExternalBinding,
        "a Core binding stays backend-provided rather than a native host import"
    );

    let (_, function) = surface
        .binding_packages
        .resolve_package_function("@builder/game/platform", "parse_count")
        .expect("host function should register");
    let parameter_types = function
        .parameters
        .iter()
        .map(|parameter| (&parameter.language_type, parameter.access_kind))
        .collect::<Vec<_>>();
    assert_eq!(
        parameter_types,
        vec![
            (
                &ExternalSignatureType::Abi(ExternalAbiType::Utf8Str),
                ExternalAccessKind::Shared
            ),
            (
                &ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::U8)),
                ExternalAccessKind::Shared
            ),
        ]
    );
    let returns = function
        .return_contract
        .ordinary()
        .expect("host function has an ordinary return contract");
    let return_types = returns
        .success
        .iter()
        .map(|slot| &slot.value_type)
        .collect::<Vec<_>>();
    assert_eq!(
        return_types,
        vec![&ExternalSignatureType::Abi(ExternalAbiType::Fixed(
            FixedScalar::U32
        ))]
    );
    assert_eq!(returns.error, Some(&ExternalSignatureType::BuiltinError));
}

#[test]
fn byte_and_u8_keep_distinct_identities_and_optionals_keep_their_payload() {
    let definition = BuilderDefinition::new("game")
        .host_package(
            HostPackage::new("@builder/game/platform")
                .function(HostFunction::new("octet").parameter(HostType::Byte))
                .function(HostFunction::new("number").parameter(HostType::U8))
                .function(
                    HostFunction::new("maybe_name").returns(HostType::optional(HostType::String)),
                ),
        )
        .finish()
        .expect("definition should finish");
    let registry = &definition.surface().binding_packages;

    let parameter = |name: &str| {
        registry
            .resolve_package_function("@builder/game/platform", name)
            .expect("function should register")
            .1
            .parameters[0]
            .language_type
            .clone()
    };
    assert_eq!(
        parameter("octet"),
        ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::Byte))
    );
    assert_eq!(
        parameter("number"),
        ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::U8))
    );

    let (_, maybe_name) = registry
        .resolve_package_function("@builder/game/platform", "maybe_name")
        .expect("function should register");
    let maybe_name_returns = maybe_name
        .return_contract
        .ordinary()
        .expect("host function has an ordinary return contract");
    assert_eq!(
        maybe_name_returns.success[0].value_type,
        ExternalSignatureType::Optional(Box::new(ExternalSignatureType::Abi(
            ExternalAbiType::Utf8Str
        )))
    );
    assert_eq!(maybe_name_returns.error, None);
}

#[test]
fn finish_rejects_host_signatures_outside_the_v1_profile() {
    let cases = [
        (
            "nested optional",
            "nested",
            HostFunction::new("nested")
                .returns(HostType::optional(HostType::optional(HostType::I32))),
        ),
        (
            "two success values",
            "pair",
            HostFunction::new("pair")
                .returns(HostType::I32)
                .returns(HostType::I32),
        ),
        (
            "private field spelling on a function",
            "_read",
            HostFunction::new("_read"),
        ),
        (
            "function name with a path separator",
            "read/file",
            HostFunction::new("read/file"),
        ),
    ];

    for (case, offender, function) in cases {
        let message = invalid_definition_message(
            case,
            BuilderDefinition::new("game")
                .host_package(HostPackage::new("@builder/game/platform").function(function))
                .finish(),
        );
        assert!(message.contains(offender), "{case}: {message}");
    }
}

#[test]
fn finish_rejects_duplicate_and_overlapping_registrations() {
    let ui_dir = package_dir();
    let source = |path: &str| SourcePackage::new(path).from_dir(ui_dir.path());
    let cases = [
        (
            "duplicate source package",
            "@builder/game/ui",
            BuilderDefinition::new("game")
                .source_package(source("@builder/game/ui"))
                .source_package(source("@builder/game/ui")),
        ),
        (
            "case-only duplicate source package",
            "@builder/game/UI",
            BuilderDefinition::new("game")
                .source_package(source("@builder/game/ui"))
                .source_package(source("@builder/game/UI")),
        ),
        (
            "duplicate host package",
            "@builder/game/platform",
            BuilderDefinition::new("game")
                .host_package(HostPackage::new("@builder/game/platform"))
                .host_package(HostPackage::new("@builder/game/platform")),
        ),
        (
            "case-only duplicate host package",
            "@builder/game/PLATFORM",
            BuilderDefinition::new("game")
                .host_package(HostPackage::new("@builder/game/platform"))
                .host_package(HostPackage::new("@builder/game/PLATFORM")),
        ),
        (
            "conflicting host signatures",
            "read",
            BuilderDefinition::new("game").host_package(
                HostPackage::new("@builder/game/platform")
                    .function(HostFunction::new("read").returns(HostType::String))
                    .function(HostFunction::new("read").returns(HostType::I32)),
            ),
        ),
        (
            "source and host at one path",
            "@builder/game/ui",
            BuilderDefinition::new("game")
                .source_package(source("@builder/game/ui"))
                .host_package(HostPackage::new("@builder/game/ui")),
        ),
        (
            "host package nested in a source package",
            "@builder/game/ui/native",
            BuilderDefinition::new("game")
                .source_package(source("@builder/game/ui"))
                .host_package(HostPackage::new("@builder/game/ui/native")),
        ),
        (
            "source package nested in a source package",
            "@builder/game/ui/widgets",
            BuilderDefinition::new("game")
                .source_package(source("@builder/game/ui"))
                .source_package(source("@builder/game/ui/widgets")),
        ),
        (
            "source and host differing only by case",
            "@builder/game/UI",
            BuilderDefinition::new("game")
                .source_package(source("@builder/game/UI"))
                .host_package(HostPackage::new("@builder/game/ui")),
        ),
        (
            "flat builder source package",
            "@ui",
            BuilderDefinition::new("game").source_package(source("@ui")),
        ),
        (
            "flat builder host package",
            "@platform",
            BuilderDefinition::new("game").host_package(HostPackage::new("@platform")),
        ),
        (
            "reserved namespace root as a source package",
            "@builder",
            BuilderDefinition::new("game").source_package(source("@builder")),
        ),
        (
            "reserved namespace root as a host package",
            "@builder",
            BuilderDefinition::new("game").host_package(HostPackage::new("@builder")),
        ),
        (
            "Core package claimed by the builder",
            "@core/game",
            BuilderDefinition::new("game").source_package(source("@core/game")),
        ),
        (
            "case-only Core package claimed by the builder",
            "@Core/Game",
            BuilderDefinition::new("game").host_package(HostPackage::new("@Core/Game")),
        ),
    ];

    for (case, offender, draft) in cases {
        let message = invalid_definition_message(case, draft.finish());
        assert!(message.contains(offender), "{case}: {message}");
    }

    BuilderDefinition::new("game")
        .source_package(source("@builder/game/ui"))
        .host_package(HostPackage::new("@builder/game/uikit"))
        .finish()
        .expect("sibling paths sharing a prefix do not overlap");

    let definition = BuilderDefinition::new("game")
        .source_package(source("@builder/web/site"))
        .host_package(HostPackage::new("@builder/web/page"))
        .finish()
        .expect("nested sibling source and host packages do not overlap");
    assert!(
        definition
            .surface()
            .source_packages
            .get_root("builder/web/site")
            .is_some()
    );
}

#[test]
fn finish_rejects_reserved_and_malformed_package_paths() {
    let dir = package_dir();
    for path in [
        "@project",
        "@Project",
        "@core",
        "@CORE/game",
        "@builder",
        "@BUILDER/game",
        "@ui",
        "ui",
        "@builder/game/ui#x",
    ] {
        let message = invalid_definition_message(
            &format!("source package {path}"),
            BuilderDefinition::new("game")
                .source_package(SourcePackage::new(path).from_dir(dir.path()))
                .finish(),
        );
        assert!(message.contains(path), "{message}");
        let message = invalid_definition_message(
            &format!("host package {path}"),
            BuilderDefinition::new("game")
                .host_package(HostPackage::new(path))
                .finish(),
        );
        assert!(message.contains(path), "{message}");
    }
}

#[test]
fn builder_packages_register_below_an_explicit_group() {
    let dir = package_dir();
    let definition = BuilderDefinition::new("game")
        .source_package(SourcePackage::new("@builder/game/ui").from_dir(dir.path()))
        .host_package(HostPackage::new("@builder/game/platform"))
        .finish()
        .expect("a custom builder group is the one legal Builder package location");
    let surface = definition.surface();

    let root = surface
        .source_packages
        .get_root("builder/game/ui")
        .expect("the grouped source package registers under its full prefix");
    assert_eq!(root.metadata.origin, PackageOrigin::Builder);
    assert!(
        surface
            .binding_packages
            .get_package("@builder/game/platform")
            .is_some(),
        "the grouped host package registers under its full path"
    );
    for bare in ["builder", "game", "ui"] {
        assert!(
            surface.source_packages.get_root(bare).is_none(),
            "'{bare}' must not become a package surface"
        );
        assert!(
            surface
                .binding_packages
                .get_package(&format!("@{bare}"))
                .is_none(),
            "@{bare} must not become a binding package"
        );
    }
}

#[test]
fn finish_rejects_source_packages_without_an_installed_directory() {
    let dir = package_dir();
    let missing = dir.path().join("missing");

    invalid_definition_message(
        "no directory",
        BuilderDefinition::new("game")
            .source_package(SourcePackage::new("@builder/game/ui"))
            .finish(),
    );
    invalid_definition_message(
        "missing directory",
        BuilderDefinition::new("game")
            .source_package(SourcePackage::new("@builder/game/ui").from_dir(&missing))
            .finish(),
    );
    for (case, root) in [
        ("relative existing directory", "."),
        ("relative missing directory", "installed-packages/ui"),
    ] {
        let message = invalid_definition_message(
            case,
            BuilderDefinition::new("game")
                .source_package(SourcePackage::new("@builder/game/ui").from_dir(root))
                .finish(),
        );
        assert!(message.contains("@builder/game/ui"), "{case}: {message}");
        assert!(message.contains(root), "{case}: {message}");
    }
}

#[test]
fn finish_renders_package_roots_as_portable_text() {
    let message = invalid_definition_message(
        "backslash relative directory",
        BuilderDefinition::new("game")
            .source_package(
                SourcePackage::new("@builder/game/ui").from_dir("installed-packages\\ui"),
            )
            .finish(),
    );

    assert!(
        message.contains("directory 'installed-packages/ui' must be an absolute path"),
        "package root prose must use portable display text: {message}"
    );
}

#[test]
fn core_source_package_paths_reject_builder_source_and_host_packages() {
    let custom_package_dir = package_dir();

    for (case, path) in [
        ("html", "@core/html"),
        ("html nested", "@core/html/docs"),
        ("css", "@core/css"),
        ("css nested", "@core/css/docs"),
        ("html case variant", "@Core/HTML"),
        ("css case variant", "@Core/CSS"),
    ] {
        let message = invalid_definition_message(
            case,
            BuilderDefinition::new("game")
                .source_package(SourcePackage::new(path).from_dir(custom_package_dir.path()))
                .finish(),
        );
        assert!(
            message.contains("reserved for official Core packages"),
            "{case}: {message}"
        );
        let message = invalid_definition_message(
            &format!("host {case}"),
            BuilderDefinition::new("game")
                .host_package(HostPackage::new(path))
                .finish(),
        );
        assert!(
            message.contains("reserved for official Core packages"),
            "host {case}: {message}"
        );
    }
}

#[test]
fn minimal_sdk_builder_preserves_official_core_source_roots() {
    use crate::builder_surface::BuilderSurface;
    use crate::builder_surface::PackageMetadata;
    use crate::builder_surface::definition::CORE_SOURCE_PACKAGE_PREFIXES;
    use crate::builder_surface::source_package_registry::ProvidedSourceRoot;

    assert_eq!(
        CORE_SOURCE_PACKAGE_PREFIXES,
        ["core/html", "core/css"],
        "every builder receives exactly the Core HTML and CSS source packages"
    );
    let definition = BuilderDefinition::new("game")
        .finish()
        .expect("a minimal SDK builder should finish");
    let surface = definition.surface();
    for prefix in CORE_SOURCE_PACKAGE_PREFIXES {
        let root = surface
            .source_packages
            .get_root(prefix)
            .unwrap_or_else(|| panic!("minimal SDK builder should keep official @{prefix}"));
        assert_eq!(root.metadata, PackageMetadata::source(PackageOrigin::Core));
        assert!(matches!(
            &root.root,
            ProvidedSourceRoot::Filesystem(path)
                if path == &BuilderSurface::builtin_source_package_root(prefix)
        ));
    }
    assert_eq!(
        surface.source_packages.iter().count(),
        CORE_SOURCE_PACKAGE_PREFIXES.len(),
        "a minimal SDK builder registers no other source package"
    );
    for removed in ["html", "styles"] {
        assert!(
            surface.source_packages.get_root(removed).is_none(),
            "the removed flat @{removed} package must not stay registered"
        );
    }
    assert!(
        surface
            .binding_packages
            .get_package("@builder/web/canvas")
            .is_none(),
        "official source roots must not load the HTML canvas binding"
    );
    assert!(
        surface
            .source_packages
            .get_root("builder/web/site")
            .is_none()
    );
}

#[test]
fn builder_identity_must_be_a_moth_identifier() {
    for identity in ["", "game builder", "1game", "game/ui"] {
        invalid_definition_message(
            &format!("identity {identity:?}"),
            BuilderDefinition::new(identity).finish(),
        );
    }
}

#[test]
fn first_party_builder_identities_are_reserved() {
    for identity in ["html", "HTML", "Html"] {
        let message = invalid_definition_message(
            &format!("identity {identity:?}"),
            BuilderDefinition::new(identity).finish(),
        );
        assert!(message.contains("first-party"), "{identity:?}: {message}");
    }
    BuilderDefinition::new("html_site")
        .finish()
        .expect("an identity that only starts with a reserved name is valid");
}

#[test]
fn source_kinds_are_opt_in_for_markdown_and_fixed_for_templates() {
    let plain = BuilderDefinition::new("game").finish().expect("valid");
    assert_eq!(
        plain.surface().source_file_kinds.kind_for_extension("mtf"),
        Some(crate::builder_surface::SourceFileKind::MothTemplate),
        "`.mtf` is compiler-supported under a builder that selects no source kinds"
    );
    assert_eq!(
        plain.surface().source_file_kinds.kind_for_extension("md"),
        None
    );

    let documents = BuilderDefinition::new("game")
        .markdown()
        .finish()
        .expect("markdown needs no template prelude");
    assert_eq!(
        documents
            .surface()
            .source_file_kinds
            .kind_for_extension("mtf"),
        Some(crate::builder_surface::SourceFileKind::MothTemplate)
    );
    assert_eq!(
        documents
            .surface()
            .source_file_kinds
            .kind_for_extension("md"),
        Some(crate::builder_surface::SourceFileKind::PlainMarkdown)
    );
}

#[test]
fn finish_registers_the_builder_config_section_with_output_roots() {
    let definition = BuilderDefinition::new("game")
        .config("game", |config| {
            config.string("asset_root").default("assets");
            config.bool("debug_overlay").default(false);
            config.string("level").required();
        })
        .finish()
        .expect("a valid config section should finish");

    let sections = definition.surface().config_schemas.project_sections();
    assert_eq!(sections.len(), 1, "one definition registers one section");
    let section = &sections[0];
    assert_eq!(section.name.as_ref(), "game");
    let mut field_names = section_field_names(section);
    field_names.sort_unstable();
    assert_eq!(
        field_names,
        [
            "asset_root",
            "debug_overlay",
            "dev_output",
            "level",
            "release_output"
        ]
    );

    let field = |name: &str| {
        section
            .fields
            .iter()
            .find(|field| field.name.as_ref() == name)
            .unwrap_or_else(|| panic!("declared setting '{name}' should register"))
    };
    assert!(field("level").required);
    assert!(!field("asset_root").required);
    assert!(field("asset_root").default.is_some());
    assert!(field("debug_overlay").default.is_some());
    assert!(field("dev_output").default.is_some());
    assert!(field("release_output").default.is_some());
}

#[test]
fn finish_rejects_invalid_builder_config_sections() {
    let cases = [
        (
            "second section",
            "site",
            BuilderDefinition::new("game")
                .config("game", |_config| {})
                .config("site", |_config| {}),
        ),
        (
            "section name that is not a Moth identifier",
            "game site",
            BuilderDefinition::new("game").config("game site", |_config| {}),
        ),
        (
            "reserved section name",
            "_if",
            BuilderDefinition::new("game").config("_if", |_config| {}),
        ),
        (
            "reserved field name",
            "_if",
            BuilderDefinition::new("game").config("game", |config| {
                config.string("_if");
            }),
        ),
        (
            "compiler-owned project section",
            "project",
            BuilderDefinition::new("game").config("project", |_config| {}),
        ),
        (
            "first-party builder section",
            "html",
            BuilderDefinition::new("game").config("html", |_config| {}),
        ),
        (
            "case-only first-party builder section",
            "HTML",
            BuilderDefinition::new("game").config("HTML", |_config| {}),
        ),
        (
            "duplicate string field",
            "asset_root",
            BuilderDefinition::new("game").config("game", |config| {
                config.string("asset_root");
                config.string("asset_root");
            }),
        ),
        (
            "field name shared by a string and a bool",
            "asset_root",
            BuilderDefinition::new("game").config("game", |config| {
                config.string("asset_root");
                config.bool("asset_root");
            }),
        ),
        (
            "field name that is not a Moth identifier",
            "asset root",
            BuilderDefinition::new("game").config("game", |config| {
                config.string("asset root");
            }),
        ),
        (
            "reserved development output root",
            "dev_output",
            BuilderDefinition::new("game").config("game", |config| {
                config.string("dev_output").default("site");
            }),
        ),
        (
            "reserved release output root declared as a bool",
            "release_output",
            BuilderDefinition::new("game").config("game", |config| {
                config.bool("release_output");
            }),
        ),
        (
            "required string field with a default",
            "asset_root",
            BuilderDefinition::new("game").config("game", |config| {
                config.string("asset_root").required().default("assets");
            }),
        ),
        (
            "required bool field with a default",
            "debug_overlay",
            BuilderDefinition::new("game").config("game", |config| {
                config.bool("debug_overlay").default(false).required();
            }),
        ),
    ];

    for (case, offender, draft) in cases {
        let message = invalid_definition_message(case, draft.finish());
        assert!(message.contains(offender), "{case}: {message}");
    }
}

#[test]
fn independent_definitions_do_not_share_config_sections() {
    let first = BuilderDefinition::new("game")
        .config("game", |config| {
            config.string("asset_root").default("assets");
        })
        .finish()
        .expect("the first definition should finish");
    let second = BuilderDefinition::new("game")
        .config("site", |_config| {})
        .finish()
        .expect("the second definition should finish");

    let first_sections = first.surface().config_schemas.project_sections();
    let second_sections = second.surface().config_schemas.project_sections();
    assert_eq!(first_sections[0].name.as_ref(), "game");
    assert_eq!(second_sections[0].name.as_ref(), "site");

    let mut first_fields = section_field_names(&first_sections[0]);
    first_fields.sort_unstable();
    assert_eq!(first_fields, ["asset_root", "dev_output", "release_output"]);

    let mut second_fields = section_field_names(&second_sections[0]);
    second_fields.sort_unstable();
    assert_eq!(second_fields, ["dev_output", "release_output"]);
}

/// Field names of one registered builder section, in registration order.
fn section_field_names(
    section: &crate::builder_surface::config_schema::NamedConfigSectionSchema,
) -> Vec<&str> {
    section
        .fields
        .iter()
        .map(|field| field.name.as_ref())
        .collect()
}
