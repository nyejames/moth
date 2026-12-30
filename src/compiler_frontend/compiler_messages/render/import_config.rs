//! Config, import, and path diagnostic prose.
//!
//! WHAT: renders diagnostics tied to project configuration, source dependencies, and compile-time paths.
//! WHY: these messages share path/string-table formatting concerns and are separate from
//! expression/type/rule diagnostic rendering.

use super::*;
use crate::compiler_frontend::compiler_messages::diagnostics::families::imports::{
    DirectSymbolPathImportView, DuplicateImportSurfaceMemberView,
    DuplicateMothTemplateInputPathView, ExplicitMothExtensionView, ExplicitSourceExtensionView,
    InvalidExternalModuleView, InvalidImportPathView, InvalidNamespaceDefaultNameView,
    InvalidSourceFileEntryView, InvalidWatModuleCode, InvalidWatModuleView,
    MissingImportTargetView, MothTemplateInputsShareNoCommonAncestorView,
    UnsupportedExternalExtensionView, UnsupportedSourceFileKindView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::InvalidCompileTimePathView;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::InvalidDependencyClauseView;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::{
    DependencyNamespaceUsedAsValueView, InvalidConfigView, NamespaceTypeValueMisuseView,
    NestedDependencyTraversalView, ProjectEntryExtensionRequiredView, decode_invalid_config,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::{
    InvalidFileSelectorView, InvalidPathView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::view::DiagnosticView;
use crate::compiler_frontend::compiler_messages::{CompilerStage, InvalidFileSelectorReason};

pub(crate) fn invalid_config_message(
    key: Option<StringId>,
    reason: &InvalidConfigReason,
    string_table: &dyn StringTableResolver,
) -> String {
    let key_name = key.map(|key| string_table.resolve(key).to_owned());
    let key_label = key_name.as_deref().unwrap_or("config");

    match reason {
        InvalidConfigReason::DuplicateKey => {
            if let Some(key_name) = key_name {
                format!("Setting '{key_name}' is supplied more than once. Each setting takes one value.")
            } else {
                "Duplicate name found. Each name in `@config.moth` must be unique.".to_owned()
            }
        }
        InvalidConfigReason::FileValuePathUnsupported => {
            "`@config.moth` cannot use file-value paths. Config defines build inputs and has no output URL context.".to_owned()
        }
        InvalidConfigReason::FunctionUnsupported => {
            "`@config.moth` does not support user-defined functions. Use earlier private helper constants for reusable folded values.".to_owned()
        }
        InvalidConfigReason::TraitDeclarationUnsupported => {
            "`@config.moth` does not support trait declarations. Use ordinary source files for trait contracts.".to_owned()
        }
        InvalidConfigReason::NamedTypeUnsupported => {
            "`@config.moth` cannot project named Custom Types or type aliases as folded values. Declare anonymous constant helpers first, then reference them by name.".to_owned()
        }
        InvalidConfigReason::MutableBindingUnsupported => {
            "`@config.moth` bindings are immutable. Declare a helper with `name #= value`, or supply a setting with `[in name, value]`.".to_owned()
        }
        InvalidConfigReason::PlainBindingUnsupported => {
            format!(
                "`@config.moth` has no runtime bindings. Declare a helper constant with `{key_label} #= value`."
            )
        }
        InvalidConfigReason::UnsupportedStatement => {
            "`@config.moth` supports direct named inserts and private compile-time helper constants only.".to_owned()
        }
        InvalidConfigReason::StandaloneTemplateUnsupported => {
            "`@config.moth` supports only direct named inserts, such as `[in version:1.0.0]`. Other templates and page fragments are not allowed.".to_owned()
        }
        InvalidConfigReason::ConfigQualifierFixedField => format!(
            "Setting '{key_label}' is fixed and cannot depend on `$config` inputs."
        ),
        InvalidConfigReason::ProjectGlobalsNameReserved => {
            "The name `project` is reserved for the explicit `@project` project-globals dependency and cannot be claimed by a module or source package.".to_owned()
        }
        InvalidConfigReason::ConfigContractNameInvalid => format!(
            "Setting '{key_label}' must use a lower_snake_case name so it can be supplied as a build input."
        ),
        InvalidConfigReason::ConfigQualifierInvalidPlacement => {
            "`$config` is valid only above a top-level compile-time declaration with an explicit type."
                .to_owned()
        }
        InvalidConfigReason::ConfigQualifierUnsupportedType => {
            "`$config` accepts only String, Bool, Char, exact integer and binary-float types, and their optional forms."
                .to_owned()
        }
        InvalidConfigReason::ConfigContractConflict {
            first,
            conflicting,
        } => format!(
            "Config contract '{key_label}' conflicts with another contract: {} versus {}.",
            string_table.resolve(*first),
            string_table.resolve(*conflicting)
        ),
        InvalidConfigReason::UnknownBuildConfigInput {
            key,
            provided_argument_index,
        } => {
            let location = provided_argument_index
                .map(|index| format!(" The supplied value came from --input argument position {index}."))
                .unwrap_or_default();
            format!(
                "Unknown build-config input '{}'. No selected project or source contract declares this name.{location}",
                string_table.resolve(*key)
            )
        }
        InvalidConfigReason::ConfigInputTypeMismatch {
            provided,
            expected,
            provided_argument_index,
        } => {
            let location = provided_argument_index
                .map(|index| format!(" The supplied value came from --input argument position {index}."))
                .unwrap_or_default();
            let provided_name = string_table.resolve(*provided);
            let expected_name = string_table.resolve(*expected);
            let string_hint = if matches!(expected_name, "String" | "String?")
                && provided_name != "String"
            {
                " Quote the value, for example `\"42\"`, to force String interpretation."
            } else {
                ""
            };
            format!(
                "Config input for '{key_label}' has type {provided_name}, but the contract requires {expected_name}.{location}{string_hint}"
            )
        }
        InvalidConfigReason::ConfigInputOutOfRange {
            literal,
            reason,
            provided_argument_index,
        } => {
            let location = provided_argument_index
                .map(|index| format!(" The supplied value came from --input argument position {index}."))
                .unwrap_or_default();
            format!(
                "Config input for '{key_label}' is rejected by its contract. {}{location}",
                invalid_number_literal_message(*literal, *reason, string_table)
            )
        }
        InvalidConfigReason::MissingConfigInput => {
            format!("Missing input for required config setting '{key_label}'.")
        }
        InvalidConfigReason::EmptyProjectSetting => {
            format!("Config setting '{key_label}' cannot be empty.")
        }
        InvalidConfigReason::UnknownKey { key } => {
            let key = string_table.resolve(*key);
            // `name` is what the project setting was called inside the old record, and it's too
            // far from `project_name` for a closest-name suggestion.
            let hint = if key == "name" {
                " The project's name is `project_name`."
            } else {
                ""
            };
            format!(
                "Unknown setting '{key}'. `@config.moth` accepts the compiler's project settings and the settings of the active builder.{hint}"
            )
        }
        InvalidConfigReason::MissingRequiredSetting { setting } => {
            let setting = string_table.resolve(*setting);
            format!(
                "`@config.moth` requires the setting '{setting}'. Supply it with `[in {setting}, value]`."
            )
        }
        InvalidConfigReason::LegacyConfigRecord { record } => {
            let record = string_table.resolve(*record);
            let example = if record == "project" {
                "`[in project_name:my_project]` and `[in version:1.0.0]`, where `name` becomes `project_name`"
            } else {
                "`[in setting_name:text]` or `[in setting_name, value]`, using each field's own name"
            };
            format!(
                "`{record} #= (...)` no longer supplies settings. Replace it with one direct insert per field: {example}. If the record is empty, delete it."
            )
        }
        InvalidConfigReason::SettingBindingUnsupported => format!(
            "A binding doesn't supply the setting '{key_label}'. Write `[in {key_label}, value]`."
        ),
        InvalidConfigReason::DependencySettingUnsupported => format!(
            "A dependency package cannot set '{key_label}'. It uses the invoking project's value."
        ),
        InvalidConfigReason::InvalidProjectSettingValue { value, expected } => format!(
            "Invalid value '{}' for config setting '{key_label}'. Expected {}.",
            string_table.resolve(*value),
            string_table.resolve(*expected)
        ),
        InvalidConfigReason::OutputPathConflict {
            output_path,
            producer,
            existing_path,
            existing_producer,
        } => output_path_conflict_message(
            string_table.resolve(*output_path),
            string_table.resolve(*producer),
            string_table.resolve(*existing_path),
            string_table.resolve(*existing_producer),
        ),
        InvalidConfigReason::InvalidArtefactOutputPath {
            output_path,
            artefact_kind,
            reason,
        } => invalid_artefact_output_path_message(
            string_table.resolve(*artefact_kind),
            string_table.resolve(*output_path),
            *reason,
        ),
        InvalidConfigReason::EntryRootPackagePrefixCollision {
            prefix,
            entry_folder,
        } => format!(
            "Entry-root folder '{}' collides with source-backed package prefix '@{}'. Ambiguous dependencies are disallowed.",
            string_table.resolve(*entry_folder),
            string_table.resolve(*prefix),
        ),
        InvalidConfigReason::ProjectPackagePrefixCollision {
            project_name,
            prefix,
            package_root,
        } => format!(
            "Project package '{}' collides with registered project-local source-backed package '@{}' at '{}'. The two packages would use the same stable project-local identity, so unrelated declarations could collide even when nothing imports them. Rename the project package or the registered package prefix.",
            string_table.resolve(*project_name),
            string_table.resolve(*prefix),
            string_table.resolve(*package_root),
        ),
        InvalidConfigReason::ReservedPackageNamespaceRootClaim { root, source } => format!(
            "Project source '{}' claims the reserved package namespace root '@{}'. Compiler-shipped Core packages and builder-registered packages own those roots, so a local folder, helper source or support package must not publish a name below either. Rename the claiming folder or source file; an entry-only module keeps its directory name because it publishes nothing.",
            string_table.resolve(*source),
            string_table.resolve(*root),
        ),
        InvalidConfigReason::SourcePackageMissingRoot { prefix, root } => format!(
            "Source-backed package '@{}' at '{}' is missing its required '@package.moth' support facade. Every registered source-backed package publishes its external API through a directly contained '@package.moth'; '@mod.moth' alone is an internal normal-position scope and '@entry.moth' alone publishes no importable surface.",
            string_table.resolve(*prefix),
            string_table.resolve(*root),
        ),
        InvalidConfigReason::NoRootModuleEntries { entry_root } => format!(
            "No executable entry root was found under '{}'. Expected at least one '@entry.moth' file in the selected project tree. Use `moth check` to validate projects that contain only API facade roots.",
            string_table.resolve(*entry_root),
        ),
        InvalidConfigReason::AliasedModuleRootFiles {
            first_root,
            second_root,
            target,
        } => format!(
            "Module root files '{}' and '{}' resolve to the same physical source file '{}'. Each physical module root file may be claimed by only one structural module. Keep one root file per structural module or give each root marker its own source file.",
            string_table.resolve(*first_root),
            string_table.resolve(*second_root),
            string_table.resolve(*target),
        ),
        InvalidConfigReason::ModuleRootFileOutsideClaimingModule {
            root_file,
            claiming_directory,
            target,
        } => format!(
            "Module root file '{}' in directory '{}' resolves to '{}', which is not owned by that structural module. A module root must resolve to a source file inside the module it roots.",
            string_table.resolve(*root_file),
            string_table.resolve(*claiming_directory),
            string_table.resolve(*target),
        ),
        InvalidConfigReason::ModuleRootFileNotRegularFile {
            root_file,
            directory,
            target,
        } => format!(
            "Module root marker '{}' in directory '{}' is not a regular source file (resolved to '{}'). Every '@mod.moth', '@package.moth' or '@entry.moth' root must be a regular file, not a directory or other filesystem entry.",
            string_table.resolve(*root_file),
            string_table.resolve(*directory),
            string_table.resolve(*target),
        ),
        InvalidConfigReason::SourceFileFolderCollision {
            file_name,
            folder_name,
            directory,
        } => format!(
            "Project structure collision: '{}' and folder '{}' share the same dependency name in '{}'. Compiler-recognized source files and folders in the same directory must have unique dependency names. Rename one of them to keep dependency paths unambiguous.",
            string_table.resolve(*file_name),
            string_table.resolve(*folder_name),
            string_table.resolve(*directory),
        ),
        InvalidConfigReason::InvalidModuleRootFileName {
            file_name,
            directory,
        } => format!(
            "Invalid module root filename '{}' in '{}'. The reserved names are case-sensitive: '@mod.moth', '@package.moth' and '@entry.moth' are module roots, '@config.moth' configures a build and '@resources.moth' marks a resource directory.",
            string_table.resolve(*file_name),
            string_table.resolve(*directory),
        ),
        InvalidConfigReason::ResourceRootContent => {
            "'@resources.moth' accepts only whitespace and ordinary '--' line comments. '--[' starts documentation.".to_owned()
        }
        InvalidConfigReason::ResourceRootCollision { marker, other } => format!(
            "Resource marker '{}' competes with '{}' for the same visible name. Only roots in the same directory can share that name.",
            string_table.resolve(*marker),
            string_table.resolve(*other),
        ),
        InvalidConfigReason::ResourceRootNotRegularFile { path } => format!(
            "Resource marker '{}' must be a regular file, not a link, directory or other filesystem entry.",
            string_table.resolve(*path),
        ),
        InvalidConfigReason::ResourceRootSelectedAsEntry { path } => format!(
            "Resource marker '{}' cannot be selected as a single-file entry.",
            string_table.resolve(*path),
        ),
        InvalidConfigReason::ConfigFileSelectedAsEntry {
            file_name,
            directory,
        } => format!(
            "The build-only config file '{}' in '{}' cannot be selected as a single-file entry. It has no executable page surface; build or check its project directory so it configures the build instead.",
            string_table.resolve(*file_name),
            string_table.resolve(*directory),
        ),
        InvalidConfigReason::InvalidOutputFolder { folder, reason } => {
            invalid_output_folder_message(key_label, *folder, *reason, string_table)
        }
        InvalidConfigReason::OutputFoldersNotDistinct {
            dev_folder,
            release_folder,
        } => format!(
            "Development and release output folders '{}' and '{}' resolve to the same output root and must be distinct.",
            string_table.resolve(*dev_folder),
            string_table.resolve(*release_folder),
        ),
        InvalidConfigReason::OutputManifestOwnerConflict {
            output_root,
            existing_builder,
            existing_profile,
            active_builder,
            active_profile,
        } => format!(
            "Build output root '{}' is already owned by builder '{}' in profile '{}', but the active build is builder '{}' in profile '{}'. Choose a different output folder or remove the output only after verifying its owner.",
            string_table.resolve(*output_root),
            string_table.resolve(*existing_builder),
            string_table.resolve(*existing_profile),
            string_table.resolve(*active_builder),
            string_table.resolve(*active_profile),
        ),
    }
}

/// WHAT: renders invalid configuration from its compact reason code and ordered string facts.
/// WHY: `invalid_config_message` is the production consumer of the reconstructed
///      `InvalidConfigReason`.
pub(crate) fn render_invalid_config(
    diagnostic: &DiagnosticView<'_>,
    view: &InvalidConfigView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let (key, reason) = decode_invalid_config(view, diagnostic.string_ids())
        .expect("invalid config row stores every string required by its reason code");
    RenderedPayload {
        message: invalid_config_message(key, &reason, context.string_table),
        guidance: Vec::new(),
    }
}

pub(crate) fn render_project_entry_extension_required(
    _diagnostic: &DiagnosticView<'_>,
    facts: &ProjectEntryExtensionRequiredView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: format!(
            "Project entry file '{}' has no extension. Moth files use .moth.",
            context.string_table.resolve(facts.entry_path)
        ),
        guidance: Vec::new(),
    }
}

fn invalid_output_folder_message(
    key_label: &str,
    folder: Option<StringId>,
    reason: InvalidOutputFolderReason,
    string_table: &dyn StringTableResolver,
) -> String {
    let folder_name = folder.map(|folder| string_table.resolve(folder).to_owned());

    match reason {
        InvalidOutputFolderReason::Empty => {
            format!(
                "'{key_label}' cannot be empty. Configure a project-relative output folder in @config.moth."
            )
        }
        InvalidOutputFolderReason::NonUtf8 => {
            format!("'{key_label}' must use valid UTF-8 portable path components.")
        }
        InvalidOutputFolderReason::AbsolutePath => {
            let name = folder_name.unwrap_or_else(|| "<empty>".to_owned());
            format!("'{key_label}' '{name}' must be relative to the project root, not absolute.")
        }
        InvalidOutputFolderReason::RootOrPrefix => {
            format!(
                "'{key_label}' must be a project-relative path, not a root or platform-prefix path."
            )
        }
        InvalidOutputFolderReason::ParentDirectorySegment => {
            let name = folder_name.unwrap_or_else(|| "<empty>".to_owned());
            format!("'{key_label}' '{name}' must not contain parent-directory segments ('..').")
        }
        InvalidOutputFolderReason::CurrentDirectory => {
            format!(
                "'{key_label}' must not be '.'. Configure a named project-relative output folder."
            )
        }
        InvalidOutputFolderReason::InvalidPathComponent => {
            let name = folder_name.unwrap_or_else(|| "<empty>".to_owned());
            format!(
                "'{key_label}' '{name}' contains a Windows-incompatible or otherwise invalid path component."
            )
        }
        InvalidOutputFolderReason::VisibleDirectoryOutputPath => {
            let name = folder_name.unwrap_or_else(|| "<empty>".to_owned());
            format!(
                "'{key_label}' '{name}' must stay hidden from source discovery. Use a single name such as '_dev' or include a directory component starting with '_'."
            )
        }
        InvalidOutputFolderReason::ResolvesOutsideProjectRoot => {
            let name = folder_name.unwrap_or_else(|| "<empty>".to_owned());
            format!(
                "'{key_label}' '{name}' must resolve strictly inside the project root and may not escape through a symlink."
            )
        }
    }
}

/// Whether a file at `path` would need the directory `directory`, ignoring ASCII case.
fn is_directory_of(directory: &str, path: &str) -> bool {
    path.as_bytes().get(directory.len()) == Some(&b'/')
        && path.as_bytes()[..directory.len()].eq_ignore_ascii_case(directory.as_bytes())
}

fn output_path_conflict_message(
    path: &str,
    producer: &str,
    existing_path: &str,
    existing_producer: &str,
) -> String {
    if path == existing_path {
        format!(
            "Output path '{path}' is claimed by {producer} and by {existing_producer}. Give each output its own path."
        )
    } else if path.eq_ignore_ascii_case(existing_path) {
        format!(
            "Output path '{path}' from {producer} differs only by letter case from '{existing_path}' of {existing_producer}. Give each output its own path."
        )
    } else if is_directory_of(path, existing_path) || is_directory_of(existing_path, path) {
        format!(
            "Output path '{path}' from {producer} and '{existing_path}' of {existing_producer} can't both exist, because one is a file where the other needs a directory."
        )
    } else {
        format!(
            "Output path '{path}' from {producer} and '{existing_path}' of {existing_producer} spell a shared directory with different letter case. Give it one spelling."
        )
    }
}

fn invalid_artefact_output_path_message(
    artefact_kind: &str,
    output_path: &str,
    reason: InvalidOutputFolderReason,
) -> String {
    match reason {
        InvalidOutputFolderReason::Empty => format!(
            "{artefact_kind} output path is empty. Use a relative path under the output root."
        ),
        InvalidOutputFolderReason::NonUtf8 => format!(
            "{artefact_kind} output path '{output_path}' must use valid UTF-8 path components."
        ),
        InvalidOutputFolderReason::AbsolutePath => format!(
            "{artefact_kind} output path '{output_path}' must be relative to the output root, not absolute."
        ),
        InvalidOutputFolderReason::RootOrPrefix => format!(
            "{artefact_kind} output path '{output_path}' must not be a root or platform-prefix path."
        ),
        InvalidOutputFolderReason::ParentDirectorySegment => format!(
            "{artefact_kind} output path '{output_path}' must not contain parent-directory segments ('..')."
        ),
        InvalidOutputFolderReason::CurrentDirectory => {
            format!("{artefact_kind} output path '{output_path}' must not be '.'.")
        }
        InvalidOutputFolderReason::InvalidPathComponent => format!(
            "{artefact_kind} output path '{output_path}' contains a Windows-incompatible or otherwise invalid path component."
        ),
        InvalidOutputFolderReason::VisibleDirectoryOutputPath => format!(
            "{artefact_kind} output path '{output_path}' must include a directory component starting with '_'."
        ),
        InvalidOutputFolderReason::ResolvesOutsideProjectRoot => format!(
            "{artefact_kind} output path '{output_path}' must resolve strictly inside the project root and may not escape through a symlink."
        ),
    }
}

pub(crate) fn invalid_import_path_message(
    path: PathId,
    reason: InvalidImportPathReason,
    context: DiagnosticRenderContext<'_>,
) -> String {
    let path_text = context.render_path(path);
    match reason {
        InvalidImportPathReason::PublicRoot => {
            "Dependency paths must name a provider under the owning module root; '@/' cannot be used as a dependency.".to_owned()
        }
        InvalidImportPathReason::FilePattern => format!(
            "The pattern '@{path_text}' selects files as values, so it declares no names to depend on. Name one module or file."
        ),
        InvalidImportPathReason::CurrentDirectorySegment => format!(
            "Dependency paths resolve from the owning module root, so '@./{}' is not supported. Remove './'.",
            path_text.trim_start_matches("./")
        ),
        InvalidImportPathReason::ParentDirectorySegment => format!(
            "Dependency paths containing '..' are not supported: '{}'",
            path_text
        ),
        InvalidImportPathReason::EscapesProjectRoot => format!(
            "Dependency path escapes the project root and is not allowed: '{}'",
            path_text
        ),
        InvalidImportPathReason::EscapesSourcePackageRoot => format!(
            "Dependency path escapes the source-backed package root and is not allowed: '{}'",
            path_text
        ),
        InvalidImportPathReason::HiddenDirectory => format!(
            "Dependency path '{path_text}' enters a directory whose name starts with '_'. Such directories are excluded from the project's source tree and cannot be imported."
        ),
        InvalidImportPathReason::ImplicitPackage => format!(
            "Dependency path '{path_text}' names a compiler-owned implicit package. That package carries no source-visible dependency surface, so it cannot be imported."
        ),
        InvalidImportPathReason::CaseMismatch { provided, expected } => format!(
            "Dependency path case mismatch: '{}' should be '{}'.",
            context.string_table.resolve(provided),
            context.string_table.resolve(expected),
        ),
    }
}

pub(crate) fn render_invalid_import_path(
    _diagnostic: &DiagnosticView<'_>,
    view: &InvalidImportPathView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let reason = view
        .reason
        .to_reason(view.provided, view.expected)
        .expect("case-mismatch import paths retain both spellings");
    RenderedPayload {
        message: invalid_import_path_message(view.path, reason, context),
        guidance: Vec::new(),
    }
}

pub(crate) fn invalid_compile_time_path_message(
    path: PathId,
    reason: InvalidCompileTimePathReason,
    context: DiagnosticRenderContext<'_>,
) -> String {
    let path_text = context.render_path(path);

    match reason {
        InvalidCompileTimePathReason::MissingTarget => format!(
            "Compile-time path '{path_text}' does not exist. Check that the file exists relative to the configured path base."
        ),
        InvalidCompileTimePathReason::TargetIsDirectory => format!(
            "Compile-time path '{path_text}' is a directory. Path values name one file, so point at a file inside it or write the URL as an ordinary string."
        ),
        InvalidCompileTimePathReason::TargetNotRegular => format!(
            "Compile-time path '{path_text}' does not name a regular file. Point at a regular file or write the URL as an ordinary string."
        ),
        InvalidCompileTimePathReason::CurrentDirectorySegment => format!(
            "Compile-time path '{path_text}' contains a current-directory segment. Remove './' from the path."
        ),
        InvalidCompileTimePathReason::ParentDirectorySegment => format!(
            "Compile-time path '{path_text}' contains a parent-directory segment. Use a path rooted inside the module."
        ),
        InvalidCompileTimePathReason::CaseMismatch { provided, expected } => format!(
            "Compile-time path '{path_text}' has a case mismatch: '{}' should be '{}'.",
            context.string_table.resolve(provided),
            context.string_table.resolve(expected),
        ),
        InvalidCompileTimePathReason::EscapesModuleBoundary => format!(
            "Compile-time path '{path_text}' crosses a module boundary. Use a file owned by this module."
        ),
        InvalidCompileTimePathReason::EscapesSymlink => format!(
            "Compile-time path '{path_text}' escapes the module through a symlink. Use a target contained by this module."
        ),
        InvalidCompileTimePathReason::EscapesProjectRoot => format!(
            "Compile-time path '{path_text}' escapes the project root. Use a path inside the project root or move the target into the project."
        ),
        InvalidCompileTimePathReason::HiddenPath => format!(
            "Compile-time path '{path_text}' enters a directory whose name starts with '_'. Such directories are excluded from the project's source tree, so they cannot be imported or used as resources."
        ),
        InvalidCompileTimePathReason::ReservedConfigFile => format!(
            "Compile-time path '{path_text}' resolves to the reserved '@config.moth' file. That file is a build-owned configuration source, not a module helper, so it cannot be imported or used as a resource or content value."
        ),
        InvalidCompileTimePathReason::SharedResourceContent => format!(
            "Shared resource '{path_text}' cannot supply Content. Read it as Utf8 or Bytes, or prepare the document inside its own module."
        ),
        InvalidCompileTimePathReason::ProtectedResourceSource => format!(
            "Shared resource '{path_text}' names protected source. A directory with a module root or '@config.moth' shares only ordinary assets, not .moth, .mtf or .md files."
        ),
        InvalidCompileTimePathReason::ReservedResourceMarker => format!(
            "Compile-time path '{path_text}' names the reserved '@resources.moth' marker. Select a file inside the shared directory instead."
        ),
        InvalidCompileTimePathReason::ContentKindMismatch => format!(
            "Compile-time path '{path_text}' links to a file of another kind, so its content cannot be prepared. Use a link whose extension matches the file it points to."
        ),
        InvalidCompileTimePathReason::ExcludedDirectory => format!(
            "Moth does not compile sources from the directory holding '{path_text}', so its content cannot be prepared. Move the file into the module's own source folders."
        ),
        InvalidCompileTimePathReason::TargetNotDirectory => {
            format!("A pattern selects files from a directory, but '{path_text}' is a file.")
        }
        InvalidCompileTimePathReason::UnportableFileName => format!(
            "The pattern matches '{path_text}', whose name is not portable. Rename the file without reserved filename characters or a spelling that differs from another match only in case."
        ),
        InvalidCompileTimePathReason::InvalidUtf8 => format!(
            "The file at '{path_text}' is not valid UTF-8 text. Use '::Bytes' to read its raw bytes."
        ),
        InvalidCompileTimePathReason::PackageLibraryPath => format!(
            "Compile-time path '{path_text}' enters a package library. Use a file owned by this module or access the package through its public interface."
        ),
    }
}
/// WHAT: renders a compile-time path error from the compact path, reason code and optional case facts.
/// WHY: only `invalid_compile_time_path_message` needs the reconstructed data-carrying reason.
pub(crate) fn render_invalid_compile_time_path(
    _diagnostic: &DiagnosticView<'_>,
    facts: &InvalidCompileTimePathView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let reason = facts
        .reason
        .to_reason(facts.provided, facts.expected)
        .expect("compile-time path reason stores all required case-mismatch facts");
    RenderedPayload {
        message: invalid_compile_time_path_message(facts.path, reason, context),
        guidance: Vec::new(),
    }
}

pub(crate) fn invalid_path_message(path_kind: PathKind) -> &'static str {
    match path_kind {
        PathKind::Empty => {
            "Path cannot be empty. Paths must start with a valid prefix such as './', '../', or '@name/'."
        }
        PathKind::TrailingSeparator => {
            "Path cannot end with a trailing separator. Remove the final '/'."
        }
        PathKind::InvalidRoot => {
            "Invalid path root. Paths must start with './', '../', '@name/', or '@/'."
        }
        PathKind::InvalidComponent => {
            "Invalid path component. Use path components without syntax delimiters or cross-platform reserved filename characters."
        }
        PathKind::OnlyRootSlashSupported => {
            "Only exact \"@/\" is supported as the public root path. Use '@name/...' for rooted paths."
        }
        PathKind::EmptyComponent => "Empty path component. Consecutive separators are not allowed.",
        PathKind::WhitespaceMustBeQuoted => {
            "Path components with whitespace must be quoted. Wrap the component in double quotes."
        }
        PathKind::MissingSeparator => {
            "Missing path separator. Path components must be separated by '/'."
        }
        PathKind::MissingClosingQuote => {
            "Unclosed quoted path component. Quoted components must end with a double quote."
        }
        PathKind::InvalidEscape => {
            "Invalid escape in quoted path component. Only '\"' and '\\' are supported."
        }
        PathKind::InvalidPattern => {
            "A pattern must be the final `*.` and one extension below a named directory, for example `@posts/*.mtf`."
        }
        PathKind::LeadingAtInPathComponent => {
            "The leading '@' starts a dependency path and is not part of the module name.\n\
             Depend on the module directory, for example `@pages`.\n\
             Module-root filenames (`@mod.moth`, `@package.moth`, `@entry.moth`) are not referenced directly."
        }
    }
}

pub(crate) fn invalid_file_selector_message(reason: InvalidFileSelectorReason) -> &'static str {
    match reason {
        InvalidFileSelectorReason::Detached => {
            "Attach `::` to both the path and its selector, for example `@docs/intro.mtf::Content`."
        }
        InvalidFileSelectorReason::UnknownSelector => {
            "Expected `Content`, `Utf8`, `Bytes` or `File(...)` after `::`. Omit the selector to get the file's URL."
        }
        InvalidFileSelectorReason::UrlNeedsRecord => {
            "A path without a selector already gives the file's URL. Remove `::Url` or request it inside `File(...)`."
        }
        InvalidFileSelectorReason::RecordNeedsParentheses => {
            "`File` needs attached parentheses. Write `File()` for metadata alone or name representations inside them."
        }
        InvalidFileSelectorReason::ArgumentsNotAllowed => {
            "Only `File(...)` takes arguments. Remove the parentheses."
        }
        InvalidFileSelectorReason::UnknownRepresentation => {
            "`File(...)` accepts only the literal names `Content`, `Url`, `Utf8` and `Bytes`."
        }
        InvalidFileSelectorReason::DuplicateRepresentation => {
            "`File(...)` can name each representation only once."
        }
        InvalidFileSelectorReason::ExpectedCommaOrClose => {
            "Expected `,` or `)` after this representation in `File(...)`."
        }
        InvalidFileSelectorReason::Chained => {
            "A path takes one `::` selector. Use `File(...)` to request several representations of a file."
        }
    }
}

pub(crate) fn render_invalid_file_selector(
    _diagnostic: &DiagnosticView<'_>,
    facts: &InvalidFileSelectorView,
    _context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: invalid_file_selector_message(facts.reason).to_owned(),
        guidance: Vec::new(),
    }
}

pub(crate) fn render_invalid_path(
    _diagnostic: &DiagnosticView<'_>,
    facts: &InvalidPathView,
    _context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: invalid_path_message(facts.path_kind).to_owned(),
        guidance: Vec::new(),
    }
}

pub(crate) fn direct_symbol_path_import_message(
    path: PathId,
    context: DiagnosticRenderContext<'_>,
) -> String {
    let path_text = context.render_path(path);
    format!(
        "Direct symbol dependency paths are not supported: `@{path_text}`.\n\
         Select the symbol from its containing surface, such as `@path/to/file symbol`, \
         or bind the containing namespace and access `namespace.symbol`.",
    )
}

pub(crate) fn render_direct_symbol_path_import(
    _diagnostic: &DiagnosticView<'_>,
    view: &DirectSymbolPathImportView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: direct_symbol_path_import_message(view.path, context),
        guidance: Vec::new(),
    }
}

pub(crate) fn invalid_namespace_default_name_message(
    path: PathId,
    context: DiagnosticRenderContext<'_>,
) -> String {
    let path_text = context.render_path(path);
    let stem = path_text.rsplit('/').next().unwrap_or("");
    // Ensure the rendered example includes the @ prefix that dependency paths require.
    let at_prefix = if path_text.starts_with('@') { "" } else { "@" };
    format!(
        "Cannot derive a dependency namespace name from `{stem}`.\n\
         Use an explicit alias, for example `{at_prefix}{path_text} as my_name`.",
    )
}

pub(crate) fn render_invalid_namespace_default_name(
    _diagnostic: &DiagnosticView<'_>,
    view: &InvalidNamespaceDefaultNameView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: invalid_namespace_default_name_message(view.path, context),
        guidance: Vec::new(),
    }
}

pub(crate) fn duplicate_import_surface_member_message(
    surface_path: PathId,
    member_name: StringId,
    context: DiagnosticRenderContext<'_>,
) -> String {
    let path_text = context.render_path(surface_path);
    let member = context.string_table.resolve(member_name);
    format!(
        "Dependency surface `{path_text}` exposes more than one member named `{member}`.\n\
         Moth dependency namespace records require unique member names, even across value and type contexts.\n\
         Rename or alias one of the exported members.",
    )
}

pub(crate) fn render_duplicate_import_surface_member(
    _diagnostic: &DiagnosticView<'_>,
    view: &DuplicateImportSurfaceMemberView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: duplicate_import_surface_member_message(
            view.surface_path,
            view.member_name,
            context,
        ),
        guidance: Vec::new(),
    }
}

pub(crate) fn explicit_moth_extension_message(
    path: PathId,
    context: DiagnosticRenderContext<'_>,
) -> String {
    let path_text = context.render_path(path);
    let extensionless_path = path_text.strip_suffix(".moth").unwrap_or(&path_text);
    format!(
        "Dependency paths must not include the `.moth` extension: `@{path_text}`.\n\
         Use `@{extensionless_path}` instead.",
    )
}

pub(crate) fn render_explicit_moth_extension(
    _diagnostic: &DiagnosticView<'_>,
    view: &ExplicitMothExtensionView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: explicit_moth_extension_message(view.path, context),
        guidance: Vec::new(),
    }
}

pub(crate) fn explicit_source_extension_message(
    path: PathId,
    extension: StringId,
    context: DiagnosticRenderContext<'_>,
) -> String {
    let path_text = context.render_path(path);
    let extension = context.string_table.resolve(extension);
    let file_path = path_text
        .find(&format!(".{extension}/"))
        .map_or(path_text.as_str(), |dot| {
            &path_text[..=dot + extension.len()]
        });
    format!(
        "`@{file_path}` is a content file, so it declares no names to depend on.\n\
         Use its content as a value: `@{file_path}::Content`.",
    )
}

pub(crate) fn render_explicit_source_extension(
    _diagnostic: &DiagnosticView<'_>,
    view: &ExplicitSourceExtensionView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: explicit_source_extension_message(view.path, view.extension, context),
        guidance: Vec::new(),
    }
}

pub(crate) fn unsupported_source_file_kind_message(
    path: PathId,
    extension: StringId,
    context: DiagnosticRenderContext<'_>,
) -> String {
    let path_text = context.render_path(path);
    let extension = context.string_table.resolve(extension);
    format!(
        "`@{path_text}::Content` is not available because this builder does not support `.{extension}` content files.\n\
         Use an `.mtf` file, or select `::Utf8` for the file's own text.",
    )
}

pub(crate) fn render_unsupported_source_file_kind(
    _diagnostic: &DiagnosticView<'_>,
    view: &UnsupportedSourceFileKindView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: unsupported_source_file_kind_message(view.path, view.extension, context),
        guidance: Vec::new(),
    }
}

pub(crate) fn invalid_source_file_entry_message(
    path: PathId,
    extension: StringId,
    context: DiagnosticRenderContext<'_>,
) -> String {
    let path_text = context.render_path(path);
    let extension = context.string_table.resolve(extension);
    format!(
        "Entry file `{path_text}` uses the `.{extension}` source-file kind, but source assets cannot be compiled as page or module entries.\n\
         Depend on this file from a `.moth` entry file using extensionless dependency syntax, or select a `.moth` entry file such as `@entry.moth` as the build entry.",
    )
}

pub(crate) fn render_invalid_source_file_entry(
    _diagnostic: &DiagnosticView<'_>,
    view: &InvalidSourceFileEntryView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: invalid_source_file_entry_message(view.path, view.extension, context),
        guidance: Vec::new(),
    }
}

pub(crate) fn duplicate_moth_template_input_path_message(
    path: PathId,
    context: DiagnosticRenderContext<'_>,
) -> String {
    let path_text = context.render_path(path);
    format!(
        "Moth template input `{path_text}` duplicates another input in this direct compile \
         request. Each file or in-memory display path must be unique and must resolve to a \
         distinct request-relative identity."
    )
}

pub(crate) fn render_duplicate_moth_template_input_path(
    _diagnostic: &DiagnosticView<'_>,
    view: &DuplicateMothTemplateInputPathView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: duplicate_moth_template_input_path_message(view.path, context),
        guidance: Vec::new(),
    }
}

pub(crate) fn moth_template_inputs_share_no_common_ancestor_message(
    first_path: PathId,
    second_path: PathId,
    context: DiagnosticRenderContext<'_>,
) -> String {
    let first_path = context.render_path(first_path);
    let second_path = context.render_path(second_path);
    format!(
        "Moth template inputs `{first_path}` and `{second_path}` share no common ancestor \
         directory, so their portable module identities cannot be derived.\n\
         Pass file inputs that live under one common directory, or give every in-memory source \
         a consistent relative display path."
    )
}

pub(crate) fn render_moth_template_inputs_share_no_common_ancestor(
    _diagnostic: &DiagnosticView<'_>,
    view: &MothTemplateInputsShareNoCommonAncestorView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: moth_template_inputs_share_no_common_ancestor_message(
            view.first_path,
            view.second_path,
            context,
        ),
        guidance: Vec::new(),
    }
}

pub(crate) fn unsupported_external_extension_message(
    path: PathId,
    extension: StringId,
    context: DiagnosticRenderContext<'_>,
) -> String {
    let path_text = context.render_path(path);
    let extension = context.string_table.resolve(extension);
    format!(
        "External file import `{path_text}` uses extension `.{extension}`, which is not supported by this builder.\n\
         Register an external import provider for `.{extension}` or depend on a Moth source file instead.",
    )
}

pub(crate) fn render_unsupported_external_extension(
    _diagnostic: &DiagnosticView<'_>,
    view: &UnsupportedExternalExtensionView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: unsupported_external_extension_message(view.path, view.extension, context),
        guidance: Vec::new(),
    }
}

pub(crate) fn render_invalid_wat_module(
    _diagnostic: &DiagnosticView<'_>,
    view: &InvalidWatModuleView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let outcome = match view.reason {
        InvalidWatModuleCode::MissingErrorAdapter
        | InvalidWatModuleCode::MissingScalarAdapter
        | InvalidWatModuleCode::UnsupportedProfile
        | InvalidWatModuleCode::UnregisteredImport => "requires an unavailable capability",
        InvalidWatModuleCode::ResourceLimit => "exceeds a preparation limit",
        InvalidWatModuleCode::BinaryValidation => "was rejected during Wasm validation",
        InvalidWatModuleCode::NonUtf8Source
        | InvalidWatModuleCode::ExpectedCoreModule
        | InvalidWatModuleCode::InvalidText
        | InvalidWatModuleCode::InvalidAssembly
        | InvalidWatModuleCode::InvalidAnnotation
        | InvalidWatModuleCode::InvalidBinding
        | InvalidWatModuleCode::SignatureMismatch
        | InvalidWatModuleCode::InvalidImport => "is invalid",
    };
    RenderedPayload {
        message: format!(
            "External WAT module `{}` {outcome}.\n{}",
            context.render_path(view.path),
            context.string_table.resolve(view.detail)
        ),
        guidance: Vec::new(),
    }
}

pub(crate) fn invalid_external_module_message(
    path: PathId,
    reason: &InvalidExternalModuleReason,
    context: DiagnosticRenderContext<'_>,
) -> String {
    let path_text = context.render_path(path);
    let string_table = context.string_table;
    let detail = match reason {
        InvalidExternalModuleReason::ReceiverMethod { moth_name } => format!(
            "JS module signature for '{}' uses a 'this' receiver parameter. Project-local JS imports must expose free functions and opaque types only.",
            string_table.resolve(*moth_name)
        ),
        InvalidExternalModuleReason::ParserDiagnostic { parser_detail } => {
            string_table.resolve(*parser_detail).to_owned()
        }
        InvalidExternalModuleReason::MixedNeverReturnContract => {
            "`-> !` is a whole return contract and cannot be combined with success returns, `Error!` or return aliases.".to_owned()
        }
        InvalidExternalModuleReason::PathContainsPackageSeparator => {
            "Its path contains `#`, which Moth package paths reserve. Rename the file.".to_owned()
        }
        InvalidExternalModuleReason::NonUtf8Source { utf8_detail } => format!(
            "Source is not valid UTF-8 ({}).",
            string_table.resolve(*utf8_detail)
        ),
        InvalidExternalModuleReason::MissingExportKeyword {
            directive,
            declaration,
            moth_name,
            js_name,
        } => {
            let directive = match directive {
                ExternalJsAnnotationDirective::Sig => "@moth.sig",
                ExternalJsAnnotationDirective::Const => "@moth.const",
            };
            let moth_name = string_table.resolve(*moth_name);
            let js_name = string_table.resolve(*js_name);
            match declaration {
                ExternalJsDeclarationKind::Function => format!(
                    "`{directive}` for `{moth_name}` applies to JavaScript function `{js_name}`, but the function is not exported. Add `export` before `function` in `{path_text}`."
                ),
                ExternalJsDeclarationKind::BlockArrow | ExternalJsDeclarationKind::Constant => {
                    format!(
                        "`{directive}` for `{moth_name}` applies to JavaScript constant `{js_name}`, but it is not exported. Add `export` before `const` in `{path_text}`."
                    )
                }
            }
        }
        InvalidExternalModuleReason::OrphanedAnnotation {
            directive,
            moth_name,
        } => {
            let (directive, supported_forms) = match directive {
                ExternalJsAnnotationDirective::Sig => (
                    "@moth.sig",
                    "`@moth.sig` must sit directly before an `export function` or block-bodied `export const` declaration.",
                ),
                ExternalJsAnnotationDirective::Const => (
                    "@moth.const",
                    "`@moth.const` must sit directly before an `export const` declaration with an unsigned decimal integer initializer.",
                ),
            };
            let moth_name = string_table.resolve(*moth_name);
            format!(
                "`{directive}` for `{moth_name}` is not followed by a supported declaration. {supported_forms}"
            )
        }
    };
    format!("External JS module `{path_text}` is invalid.\n{detail}")
}

pub(crate) fn render_invalid_external_module(
    diagnostic: &DiagnosticView<'_>,
    view: &InvalidExternalModuleView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let Some(reason) = view
        .reason_code
        .to_reason(view.binding, diagnostic.string_ids())
    else {
        crate::compiler_bug!(
            CompilerStage::DiagnosticReporting,
            "invalid external-module reason code and typed facts agree"
        );
    };
    RenderedPayload {
        message: invalid_external_module_message(view.path, &reason, context),
        guidance: Vec::new(),
    }
}

pub(crate) fn dependency_namespace_used_as_value_message(
    record_name: StringId,
    string_table: &dyn StringTableResolver,
) -> String {
    let name = string_table.resolve(record_name);
    format!(
        "`{name}` is a dependency namespace binding, not a value.\n\
         Use `{name}.member` for bound values or `{name}.Type` in type position.",
    )
}
pub(crate) fn render_dependency_namespace_used_as_value(
    _diagnostic: &DiagnosticView<'_>,
    facts: &DependencyNamespaceUsedAsValueView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: dependency_namespace_used_as_value_message(
            facts.record_name,
            context.string_table,
        ),
        guidance: Vec::new(),
    }
}

pub(crate) fn namespace_type_value_misuse_message(
    name: StringId,
    expected: NamespaceTypeValueMisuseKind,
    found: NamespaceTypeValueMisuseKind,
    string_table: &dyn StringTableResolver,
) -> String {
    let name = string_table.resolve(name);
    match (expected, found) {
        (NamespaceTypeValueMisuseKind::Type, NamespaceTypeValueMisuseKind::Value) => {
            format!(
                "`{name}` is a value member of the dependency namespace and cannot be used as a type."
            )
        }
        (NamespaceTypeValueMisuseKind::Value, NamespaceTypeValueMisuseKind::Type) => {
            format!(
                "`{name}` is a type member of the dependency namespace and cannot be used as a value."
            )
        }
        (NamespaceTypeValueMisuseKind::Value, NamespaceTypeValueMisuseKind::Namespace) => {
            format!(
                "`{name}` is a namespace member of the dependency namespace and cannot be used as a value or type."
            )
        }
        (NamespaceTypeValueMisuseKind::Type, NamespaceTypeValueMisuseKind::Namespace) => {
            format!(
                "`{name}` is a namespace member of the dependency namespace and cannot be used as a type."
            )
        }
        (NamespaceTypeValueMisuseKind::Namespace, NamespaceTypeValueMisuseKind::Value) => {
            format!(
                "`{name}` is a value member of the dependency namespace and cannot be used as a namespace."
            )
        }
        (NamespaceTypeValueMisuseKind::Namespace, NamespaceTypeValueMisuseKind::Type) => {
            format!(
                "`{name}` is a type member of the dependency namespace and cannot be used as a namespace."
            )
        }
        _ => format!("`{name}` cannot be used in this context."),
    }
}
pub(crate) fn render_namespace_type_value_misuse(
    _diagnostic: &DiagnosticView<'_>,
    facts: &NamespaceTypeValueMisuseView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: namespace_type_value_misuse_message(
            facts.name,
            facts.expected,
            facts.found,
            context.string_table,
        ),
        guidance: Vec::new(),
    }
}

pub(crate) fn nested_dependency_traversal_message() -> String {
    String::from(
        "Dependency namespace records do not expose nested filesystem paths as fields.\n\
         Bind the child path directly as a separate clause, for example `@child/path as child`.",
    )
}

pub(crate) fn render_nested_dependency_traversal(
    _diagnostic: &DiagnosticView<'_>,
    facts: &NestedDependencyTraversalView,
    _context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let _ = facts.record_name;
    RenderedPayload {
        message: nested_dependency_traversal_message(),
        guidance: Vec::new(),
    }
}

pub(crate) fn invalid_dependency_clause_message(
    reason: InvalidDependencyClauseReason,
) -> &'static str {
    match reason {
        InvalidDependencyClauseReason::MissingPath => {
            "Expected a dependency path beginning with `@`."
        }
        InvalidDependencyClauseReason::ExpectedPath => {
            "Expected a dependency path beginning with `@`, found something else."
        }
        InvalidDependencyClauseReason::ExpectedSelectionName => {
            "Expected a direct selected name. Dependency selections are flat identifiers separated by commas."
        }
        InvalidDependencyClauseReason::MissingAlias => {
            "Expected an alias after `as`.\nWrite `@path as local_name` or `@path symbol as local_name`."
        }
        InvalidDependencyClauseReason::ExpectedAliasName => "Expected alias name after `as`.",
        InvalidDependencyClauseReason::DuplicateSelectionName => {
            "A dependency clause cannot select the same surface member more than once. Keep one selection and use its local alias."
        }
        InvalidDependencyClauseReason::DuplicateSelectionLocalName => {
            "A dependency clause cannot bind two selections to the same local name. Rename or alias one selection."
        }
        InvalidDependencyClauseReason::MissingSelectionAfterComma => {
            "A dependency-clause comma must be followed by another selected name. Remove the comma to end the clause, or add the promised selection. Trailing commas are not allowed."
        }
        InvalidDependencyClauseReason::MissingCommaBetweenSelections => {
            "Dependency selections must be separated by commas. After a continued line, remove the previous comma to end the clause or complete the promised selection."
        }
        InvalidDependencyClauseReason::NamespaceAliasWithSelections => {
            "A namespace alias cannot be followed by direct selections. Use either `@path as namespace` or `@path name, other`."
        }
        InvalidDependencyClauseReason::InvalidSelectionDelimiter => {
            "Dependency selections are delimiter-free. Parentheses, pipes, colon blocks and other selection delimiters are not allowed."
        }
        InvalidDependencyClauseReason::DependencyClauseNotAllowed => {
            "Dependency clauses are not allowed in this file kind."
        }
        InvalidDependencyClauseReason::ProjectGlobalsPathReserved => {
            "The `@project` dependency namespace is reserved; only the exact `@project` root may be bound by the owning project boundary."
        }
        InvalidDependencyClauseReason::ProjectGlobalsFacadeDependencyNotAllowed => {
            "The project package facade cannot declare a dependency on its own `@project` globals."
        }
        InvalidDependencyClauseReason::ProjectGlobalsReexportNotAllowed => {
            "The reserved `@project` interface cannot be directly re-exported."
        }
        InvalidDependencyClauseReason::ProviderRequiresBinding => {
            "An explicit-extension provider clause requires a namespace alias or at least one direct selection."
        }
        InvalidDependencyClauseReason::ContinuationEnteredStatement => {
            "The comma continued the dependency clause, so this name was consumed as the next selected dependency name. Remove the comma to end the clause and start the following statement."
        }
        InvalidDependencyClauseReason::BuildQualifierNotAllowed => {
            "Build qualifiers are only accepted in top-level `@config.moth` dependency declarations."
        }
        InvalidDependencyClauseReason::FileSelectorNotAllowed => {
            "A dependency clause binds declarations, so it takes no `::` selector. Use a selected file or a generated link as an expression, for example `intro #= @docs/intro.mtf::Content`."
        }
        InvalidDependencyClauseReason::ExpectedBuildQualifier => {
            "Expected an exact ObVer build identifier immediately after `::`, for example `2027.2`."
        }
        InvalidDependencyClauseReason::ExternalPackageNameRequired => {
            "A package declaration must name one whole external package, without a route, file extension or relative path."
        }
        InvalidDependencyClauseReason::ExternalPackageSelectionsNotAllowed => {
            "An external package declaration cannot select members. Declare the whole package, optionally with `as <alias>`."
        }
        InvalidDependencyClauseReason::ReservedExternalPackageRoot => {
            "External package names and aliases cannot use the reserved roots `core`, `builder` or `project`."
        }
        InvalidDependencyClauseReason::ReservedExternalPackageBindingName => {
            "This name is reserved by Moth and cannot be used as an import root. Choose a non-reserved alias with `as`."
        }
        InvalidDependencyClauseReason::DuplicateExternalPackageRoot => {
            "Two external package declarations expose the same import root. Give one of them a different alias."
        }
        InvalidDependencyClauseReason::DuplicateExternalPackageName => {
            "An external package can be declared only once in a config file."
        }
        InvalidDependencyClauseReason::InvalidBuildYear => {
            "An ObVer year must be four ASCII digits and cannot be `0000`."
        }
        InvalidDependencyClauseReason::InvalidBuildMonth => {
            "An ObVer month must be two ASCII digits between `01` and `12`."
        }
        InvalidDependencyClauseReason::InvalidBuildDay => {
            "The day must form a valid Gregorian date with the authored ObVer year and month."
        }
        InvalidDependencyClauseReason::InvalidBuildMinor => {
            "Expected an ObVer minor counter after the date and a dot."
        }
        InvalidDependencyClauseReason::InvalidBuildMicro => {
            "Expected an ObVer micro counter after the second dot."
        }
        InvalidDependencyClauseReason::BuildCounterLeadingZero => {
            "ObVer minor and micro counters cannot have leading zeroes."
        }
        InvalidDependencyClauseReason::BuildCounterOutOfRange => {
            "ObVer minor and micro counters must be between `0` and `999999`."
        }
        InvalidDependencyClauseReason::InvalidBuildLabelStart => {
            "An ObVer label must start with a lowercase ASCII letter."
        }
        InvalidDependencyClauseReason::InvalidBuildLabelCharacter => {
            "An ObVer label can contain only lowercase ASCII letters, digits and underscores."
        }
        InvalidDependencyClauseReason::InvalidBuildLabelUnderscore => {
            "Single underscores may separate non-empty parts of an ObVer label."
        }
    }
}
pub(crate) fn render_invalid_dependency_clause(
    _diagnostic: &DiagnosticView<'_>,
    facts: &InvalidDependencyClauseView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let _ = facts.clause_kind;
    RenderedPayload {
        message: match (facts.previous_build, facts.duplicate_build) {
            (Some(previous), Some(duplicate)) => {
                let previous = context.string_table.resolve(previous);
                let duplicate = context.string_table.resolve(duplicate);
                format!(
                    "An external package can be declared only once in a config file. \
                     The previous declaration requests `{previous}` and this one requests `{duplicate}`."
                )
            }
            _ => invalid_dependency_clause_message(facts.reason).to_owned(),
        },
        guidance: Vec::new(),
    }
}

pub(crate) fn missing_import_target_message(
    path: PathId,
    context: DiagnosticRenderContext<'_>,
) -> String {
    format!("Cannot resolve dependency '{}'.", context.render_path(path))
}

pub(crate) fn render_missing_import_target(
    _diagnostic: &DiagnosticView<'_>,
    facts: &MissingImportTargetView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: missing_import_target_message(facts.path, context),
        guidance: Vec::new(),
    }
}
