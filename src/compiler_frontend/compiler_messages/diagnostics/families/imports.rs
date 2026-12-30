//! Family rows for import diagnostics.
//!
//! WHAT: compact rows, constructors, views, and renderers for import diagnostics, including reserved `UnusedImport`.
//! WHY: import diagnostics share the import band and one group table.

use super::super::schema::DiagnosticCategory;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::facts::{
    OptStringFact, OptUnitFact, PathFact, StringFact, UnitFact, unit_code,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::{
    LabelDraftMessage, LabelMessageCode,
};
use crate::compiler_frontend::compiler_messages::diagnostics::schema::{
    FamilyRow, diagnostic_family,
};
use crate::compiler_frontend::compiler_messages::render::{
    render_ambiguous_import_target, render_bare_file_import,
    render_cross_module_import_not_exported, render_direct_special_file_import,
    render_direct_symbol_path_import, render_duplicate_import_surface_member,
    render_duplicate_moth_template_input_path, render_explicit_moth_extension,
    render_explicit_source_extension, render_import_name_collision, render_invalid_external_module,
    render_invalid_import_path, render_invalid_namespace_default_name,
    render_invalid_source_file_entry, render_invalid_wat_module, render_missing_import_target,
    render_missing_module_root_public_surface, render_missing_package_symbol,
    render_moth_template_inputs_share_no_common_ancestor, render_not_exported_by_public_surface,
    render_not_exported_by_source_file, render_root_local_declaration_not_visible,
    render_unsupported_external_extension, render_unsupported_source_file_kind,
};
use crate::compiler_frontend::compiler_messages::{
    DiagnosticSeverity, ExternalJsAnnotationDirective, ExternalJsDeclarationKind,
    ImportPublicSurfaceType, InvalidExternalModuleReason, InvalidImportPathReason,
    RootLocalDeclarationRole,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringId;
unit_code! {
    impl ImportPublicSurfaceType {
        SourcePackage = 1,
        ModuleRoot = 2,
    }
}

unit_code! {
    impl RootLocalDeclarationRole {
        NormalFacade = 1,
        SupportFacade = 2,
        EntryRoot = 3,
    }
}
unit_code! {
    pub(crate) enum InvalidImportPathCode {
        PublicRoot = 1,
        CurrentDirectorySegment = 2,
        ParentDirectorySegment = 3,
        EscapesProjectRoot = 4,
        EscapesSourcePackageRoot = 5,
        CaseMismatch = 6,
        HiddenDirectory = 7,
        ImplicitPackage = 8,
        FilePattern = 9,
    }
}

unit_code! {
    pub(crate) enum InvalidExternalModuleCode {
        ReceiverMethod = 1,
        ParserDiagnostic = 2,
        NonUtf8Source = 3,
        PathContainsPackageSeparator = 4,
        MissingExportKeyword = 5,
        OrphanedAnnotation = 6,
        MixedNeverReturnContract = 7,
    }
}

unit_code! {
    pub(crate) enum InvalidWatModuleCode {
        NonUtf8Source = 1,
        ResourceLimit = 2,
        ExpectedCoreModule = 3,
        InvalidText = 4,
        InvalidAssembly = 5,
        BinaryValidation = 6,
        InvalidAnnotation = 7,
        InvalidBinding = 8,
        SignatureMismatch = 9,
        MissingErrorAdapter = 10,
        MissingScalarAdapter = 11,
        UnsupportedProfile = 12,
        UnregisteredImport = 13,
        InvalidImport = 14,
    }
}

unit_code! {
    /// The annotation directive and declaration form of one external JS binding site.
    ///
    /// WHAT: one compact word for the facts the two annotation-binding reasons need.
    /// WHY: `INVALID_EXTERNAL_MODULE` has four fact words, also holding the path, reason code and
    ///      one-based JavaScript line. The directive and declaration pair packs into this word.
    pub(crate) enum ExternalJsBindingShape {
        SigFunction = 1,
        SigConstant = 2,
        ConstConstant = 3,
        SigOrphaned = 4,
        ConstOrphaned = 5,
    }
}

impl ExternalJsBindingShape {
    fn missing_export(
        directive: ExternalJsAnnotationDirective,
        declaration: ExternalJsDeclarationKind,
    ) -> Option<Self> {
        match (directive, declaration) {
            (ExternalJsAnnotationDirective::Sig, ExternalJsDeclarationKind::Function) => {
                Some(Self::SigFunction)
            }
            (ExternalJsAnnotationDirective::Sig, ExternalJsDeclarationKind::BlockArrow) => {
                Some(Self::SigConstant)
            }
            (ExternalJsAnnotationDirective::Const, ExternalJsDeclarationKind::Constant) => {
                Some(Self::ConstConstant)
            }
            _ => {
                // Binding reports a directive that does not fit the declaration as a kind
                // mismatch or unsupported form, so no missing-export reason carries this pair.
                debug_assert!(
                    false,
                    "mismatched or unsupported external JS annotation/declaration pair"
                );
                None
            }
        }
    }

    fn orphaned(directive: ExternalJsAnnotationDirective) -> Self {
        match directive {
            ExternalJsAnnotationDirective::Sig => Self::SigOrphaned,
            ExternalJsAnnotationDirective::Const => Self::ConstOrphaned,
        }
    }

    fn missing_export_parts(
        self,
    ) -> Option<(ExternalJsAnnotationDirective, ExternalJsDeclarationKind)> {
        match self {
            Self::SigFunction => Some((
                ExternalJsAnnotationDirective::Sig,
                ExternalJsDeclarationKind::Function,
            )),
            Self::SigConstant => Some((
                ExternalJsAnnotationDirective::Sig,
                ExternalJsDeclarationKind::BlockArrow,
            )),
            Self::ConstConstant => Some((
                ExternalJsAnnotationDirective::Const,
                ExternalJsDeclarationKind::Constant,
            )),
            Self::SigOrphaned | Self::ConstOrphaned => None,
        }
    }

    fn orphaned_directive(self) -> Option<ExternalJsAnnotationDirective> {
        match self {
            Self::SigOrphaned => Some(ExternalJsAnnotationDirective::Sig),
            Self::ConstOrphaned => Some(ExternalJsAnnotationDirective::Const),
            Self::SigFunction | Self::SigConstant | Self::ConstConstant => None,
        }
    }
}

/// The compact columns one invalid-external-module reason writes.
///
/// Strings stay in the family's schema-declared string-id list; every other value occupies one
/// typed fact word.
pub(crate) struct InvalidExternalModuleColumns {
    pub code: InvalidExternalModuleCode,
    pub binding: Option<ExternalJsBindingShape>,
    pub strings: Vec<StringId>,
}

/// Exact source sites for one invalid external-module diagnostic.
///
/// WHAT: the primary authored range plus optional declaration and import-site labels.
/// WHY: provider-owned JavaScript ranges are the primary site, while the importing Moth clause
///      and the offending declaration stay related sites rather than prose.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct InvalidExternalModuleSites {
    pub(crate) primary: Option<SourceSpan>,
    pub(crate) declaration: Option<SourceSpan>,
    pub(crate) import_site: Option<SourceSpan>,
}

impl InvalidExternalModuleCode {
    pub(crate) fn of(reason: &InvalidExternalModuleReason) -> Self {
        match reason {
            InvalidExternalModuleReason::ReceiverMethod { .. } => Self::ReceiverMethod,
            InvalidExternalModuleReason::ParserDiagnostic { .. } => Self::ParserDiagnostic,
            InvalidExternalModuleReason::MixedNeverReturnContract => Self::MixedNeverReturnContract,
            InvalidExternalModuleReason::NonUtf8Source { .. } => Self::NonUtf8Source,
            InvalidExternalModuleReason::PathContainsPackageSeparator => {
                Self::PathContainsPackageSeparator
            }
            InvalidExternalModuleReason::MissingExportKeyword { .. } => Self::MissingExportKeyword,
            InvalidExternalModuleReason::OrphanedAnnotation { .. } => Self::OrphanedAnnotation,
        }
    }

    pub(crate) fn split(reason: &InvalidExternalModuleReason) -> InvalidExternalModuleColumns {
        match reason {
            InvalidExternalModuleReason::ReceiverMethod { moth_name } => {
                InvalidExternalModuleColumns {
                    code: Self::ReceiverMethod,
                    binding: None,
                    strings: vec![*moth_name],
                }
            }
            InvalidExternalModuleReason::ParserDiagnostic { parser_detail } => {
                InvalidExternalModuleColumns {
                    code: Self::ParserDiagnostic,
                    binding: None,
                    strings: vec![*parser_detail],
                }
            }
            InvalidExternalModuleReason::MixedNeverReturnContract => InvalidExternalModuleColumns {
                code: Self::MixedNeverReturnContract,
                binding: None,
                strings: Vec::new(),
            },
            InvalidExternalModuleReason::NonUtf8Source { utf8_detail } => {
                InvalidExternalModuleColumns {
                    code: Self::NonUtf8Source,
                    binding: None,
                    strings: vec![*utf8_detail],
                }
            }
            InvalidExternalModuleReason::PathContainsPackageSeparator => {
                InvalidExternalModuleColumns {
                    code: Self::PathContainsPackageSeparator,
                    binding: None,
                    strings: Vec::new(),
                }
            }
            InvalidExternalModuleReason::MissingExportKeyword {
                directive,
                declaration,
                moth_name,
                js_name,
            } => InvalidExternalModuleColumns {
                code: Self::MissingExportKeyword,
                binding: ExternalJsBindingShape::missing_export(*directive, *declaration),
                strings: vec![*moth_name, *js_name],
            },
            InvalidExternalModuleReason::OrphanedAnnotation {
                directive,
                moth_name,
            } => InvalidExternalModuleColumns {
                code: Self::OrphanedAnnotation,
                binding: Some(ExternalJsBindingShape::orphaned(*directive)),
                strings: vec![*moth_name],
            },
        }
    }

    pub(crate) fn to_reason(
        self,
        binding: Option<ExternalJsBindingShape>,
        strings: &[StringId],
    ) -> Option<InvalidExternalModuleReason> {
        match self {
            Self::ReceiverMethod => {
                let [moth_name] = strings else {
                    return None;
                };
                binding
                    .is_none()
                    .then_some(InvalidExternalModuleReason::ReceiverMethod {
                        moth_name: *moth_name,
                    })
            }
            Self::ParserDiagnostic => {
                let [parser_detail] = strings else {
                    return None;
                };
                binding
                    .is_none()
                    .then_some(InvalidExternalModuleReason::ParserDiagnostic {
                        parser_detail: *parser_detail,
                    })
            }
            Self::MixedNeverReturnContract => (binding.is_none() && strings.is_empty())
                .then_some(InvalidExternalModuleReason::MixedNeverReturnContract),
            Self::NonUtf8Source => {
                let [utf8_detail] = strings else {
                    return None;
                };
                binding
                    .is_none()
                    .then_some(InvalidExternalModuleReason::NonUtf8Source {
                        utf8_detail: *utf8_detail,
                    })
            }
            Self::PathContainsPackageSeparator => (binding.is_none() && strings.is_empty())
                .then_some(InvalidExternalModuleReason::PathContainsPackageSeparator),
            Self::MissingExportKeyword => {
                let [moth_name, js_name] = strings else {
                    return None;
                };
                let (directive, declaration) = binding?.missing_export_parts()?;
                Some(InvalidExternalModuleReason::MissingExportKeyword {
                    directive,
                    declaration,
                    moth_name: *moth_name,
                    js_name: *js_name,
                })
            }
            Self::OrphanedAnnotation => {
                let [moth_name] = strings else {
                    return None;
                };
                Some(InvalidExternalModuleReason::OrphanedAnnotation {
                    directive: binding?.orphaned_directive()?,
                    moth_name: *moth_name,
                })
            }
        }
    }
}

impl InvalidImportPathCode {
    /// Returns the compact code corresponding to an invalid-import-path reason.
    pub(crate) fn of(reason: &InvalidImportPathReason) -> Self {
        match reason {
            InvalidImportPathReason::PublicRoot => Self::PublicRoot,
            InvalidImportPathReason::CurrentDirectorySegment => Self::CurrentDirectorySegment,
            InvalidImportPathReason::ParentDirectorySegment => Self::ParentDirectorySegment,
            InvalidImportPathReason::EscapesProjectRoot => Self::EscapesProjectRoot,
            InvalidImportPathReason::EscapesSourcePackageRoot => Self::EscapesSourcePackageRoot,
            InvalidImportPathReason::HiddenDirectory => Self::HiddenDirectory,
            InvalidImportPathReason::ImplicitPackage => Self::ImplicitPackage,
            InvalidImportPathReason::FilePattern => Self::FilePattern,
            InvalidImportPathReason::CaseMismatch { .. } => Self::CaseMismatch,
        }
    }

    /// Splits the data-bearing case-mismatch reason into its two optional string facts.
    pub(crate) fn split(
        reason: &InvalidImportPathReason,
    ) -> (Self, Option<StringId>, Option<StringId>) {
        match reason {
            InvalidImportPathReason::CaseMismatch { provided, expected } => {
                (Self::CaseMismatch, Some(*provided), Some(*expected))
            }
            _ => (Self::of(reason), None, None),
        }
    }

    /// Rebuilds the reason for its existing prose helper.
    pub(crate) fn to_reason(
        self,
        provided: Option<StringId>,
        expected: Option<StringId>,
    ) -> Option<InvalidImportPathReason> {
        Some(match self {
            Self::PublicRoot => InvalidImportPathReason::PublicRoot,
            Self::CurrentDirectorySegment => InvalidImportPathReason::CurrentDirectorySegment,
            Self::ParentDirectorySegment => InvalidImportPathReason::ParentDirectorySegment,
            Self::EscapesProjectRoot => InvalidImportPathReason::EscapesProjectRoot,
            Self::EscapesSourcePackageRoot => InvalidImportPathReason::EscapesSourcePackageRoot,
            Self::HiddenDirectory => InvalidImportPathReason::HiddenDirectory,
            Self::ImplicitPackage => InvalidImportPathReason::ImplicitPackage,
            Self::FilePattern => InvalidImportPathReason::FilePattern,
            Self::CaseMismatch => InvalidImportPathReason::CaseMismatch {
                provided: provided?,
                expected: expected?,
            },
        })
    }
}

diagnostic_family! {
    UNUSED_IMPORT {
        internal: 4002,
        stable: "MOTH-IMPORT-0002",
        category: DiagnosticCategory::Import,
        severity: DiagnosticSeverity::Warning,
        title: "Unused dependency binding",
        facts: [],
        labels: [],
        extra: None,
        ctor: manual,
        #[allow(dead_code, reason = "reserved: no production producer or renderer uses this view")]
        view: UnusedImportView,
        render: none,
        reserved,
    }
}

/// The unused-import draft. No production path produces it yet, so only tests construct it.
#[cfg(test)]
pub(crate) fn unused_import(span: Option<SourceSpan>) -> DiagnosticDraft {
    DiagnosticDraft::with_facts(&UNUSED_IMPORT, span, |_cursor| Ok(()))
}

diagnostic_family! {
    MISSING_IMPORT_TARGET {
        internal: 4005,
        stable: "MOTH-IMPORT-0005",
        category: DiagnosticCategory::Import,
        severity: DiagnosticSeverity::Error,
        title: "Missing dependency target",
        facts: [path: PathFact],
        labels: [],
        extra: None,
        ctor: generated missing_import_target,
        view: MissingImportTargetView,
        render: render_missing_import_target,
    }
}

diagnostic_family! {
    AMBIGUOUS_IMPORT_TARGET {
        internal: 4006,
        stable: "MOTH-IMPORT-0006",
        category: DiagnosticCategory::Import,
        severity: DiagnosticSeverity::Error,
        title: "Ambiguous dependency target",
        facts: [path: PathFact],
        labels: [LabelMessageCode::PREVIOUS_DECLARATION],
        extra: None,
        ctor: manual,
        view: AmbiguousImportTargetView,
        render: render_ambiguous_import_target,
    }
}

/// Report one ambiguous dependency target with only its own path site.
pub(crate) fn ambiguous_import_target(path: PathId, span: Option<SourceSpan>) -> DiagnosticDraft {
    ambiguous_import_target_with_previous(path, span, None)
}

/// Report one ambiguous dependency target and label the competing authored claim.
///
/// WHY: eager route collisions have both authored operands even when no consumer references
///      either, so one label must point at the other route's operand rather than repeating the
///      primary path text only.
pub(crate) fn ambiguous_import_target_with_previous(
    path: PathId,
    span: Option<SourceSpan>,
    previous_span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let draft = DiagnosticDraft::with_facts(&AMBIGUOUS_IMPORT_TARGET, span, |cursor| {
        cursor.push::<PathFact>(&path)?;
        Ok(())
    });
    match previous_span {
        Some(previous_span) => draft.with_label(
            Some(previous_span),
            Some(LabelDraftMessage::PreviousDeclaration),
        ),
        None => draft,
    }
}

diagnostic_family! {
    BARE_FILE_IMPORT {
        internal: 4007,
        stable: "MOTH-IMPORT-0007",
        category: DiagnosticCategory::Import,
        severity: DiagnosticSeverity::Error,
        title: "Bare file dependency",
        facts: [path: PathFact],
        labels: [],
        extra: None,
        ctor: generated bare_file_import,
        view: BareFileImportView,
        render: render_bare_file_import,
    }
}

diagnostic_family! {
    DIRECT_SPECIAL_FILE_IMPORT {
        internal: 4008,
        stable: "MOTH-IMPORT-0008",
        category: DiagnosticCategory::Import,
        severity: DiagnosticSeverity::Error,
        title: "Direct special-file dependency",
        facts: [path: PathFact],
        labels: [],
        extra: None,
        ctor: generated direct_special_file_import,
        view: DirectSpecialFileImportView,
        render: render_direct_special_file_import,
    }
}

diagnostic_family! {
    IMPORT_NAME_COLLISION {
        internal: 4009,
        stable: "MOTH-IMPORT-0009",
        category: DiagnosticCategory::Import,
        severity: DiagnosticSeverity::Error,
        title: "Dependency binding name collision",
        facts: [name: StringFact],
        labels: [LabelMessageCode::PREVIOUS_DECLARATION],
        extra: None,
        ctor: manual,
        view: ImportNameCollisionView,
        render: render_import_name_collision,
    }
}

/// Stores a colliding binding name and its prior-declaration label.
pub(crate) fn import_name_collision(
    name: StringId,
    previous_span: Option<SourceSpan>,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let draft = DiagnosticDraft::with_facts(&IMPORT_NAME_COLLISION, span, |cursor| {
        cursor.push::<StringFact>(&name)?;
        Ok(())
    });
    match previous_span {
        Some(previous_span) => draft.with_label(
            Some(previous_span),
            Some(LabelDraftMessage::PreviousDeclaration),
        ),
        None => draft,
    }
}

diagnostic_family! {
    NOT_EXPORTED_BY_SOURCE_FILE {
        internal: 4010,
        stable: "MOTH-IMPORT-0010",
        category: DiagnosticCategory::Import,
        severity: DiagnosticSeverity::Error,
        title: "Not exported by source file",
        facts: [symbol_path: PathFact],
        labels: [],
        extra: None,
        ctor: generated not_exported_by_source_file,
        view: NotExportedBySourceFileView,
        render: render_not_exported_by_source_file,
    }
}

diagnostic_family! {
    NOT_EXPORTED_BY_PUBLIC_SURFACE {
        internal: 4011,
        stable: "MOTH-IMPORT-0011",
        category: DiagnosticCategory::Import,
        severity: DiagnosticSeverity::Error,
        title: "Not exported by public surface",
        facts: [
            requested_path: PathFact,
            public_surface_name: StringFact,
            public_surface_type: UnitFact<ImportPublicSurfaceType>,
        ],
        labels: [],
        extra: None,
        ctor: generated not_exported_by_public_surface,
        view: NotExportedByPublicSurfaceView,
        render: render_not_exported_by_public_surface,
    }
}

diagnostic_family! {
    MISSING_MODULE_ROOT_PUBLIC_SURFACE {
        internal: 4012,
        stable: "MOTH-IMPORT-0012",
        category: DiagnosticCategory::Import,
        severity: DiagnosticSeverity::Error,
        title: "Missing module-root public surface",
        facts: [symbol_path: PathFact],
        labels: [],
        extra: None,
        ctor: generated missing_module_root_public_surface,
        view: MissingModuleRootPublicSurfaceView,
        render: render_missing_module_root_public_surface,
    }
}

diagnostic_family! {
    MISSING_PACKAGE_SYMBOL {
        internal: 4013,
        stable: "MOTH-IMPORT-0013",
        category: DiagnosticCategory::Import,
        severity: DiagnosticSeverity::Error,
        title: "Missing package symbol",
        facts: [symbol: StringFact, package_path: StringFact],
        labels: [],
        extra: StringIds,
        ctor: manual,
        view: MissingPackageSymbolView,
        render: render_missing_package_symbol,
    }
}

/// Stores a missing package-symbol draft with one-component direct-export candidates.
pub(crate) fn missing_package_symbol(
    symbol: StringId,
    package_path: StringId,
    mut candidates: Vec<StringId>,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    candidates.sort_unstable_by_key(|id| id.index());
    candidates.dedup();
    DiagnosticDraft::with_facts(&MISSING_PACKAGE_SYMBOL, span, |cursor| {
        cursor.push::<StringFact>(&symbol)?;
        cursor.push::<StringFact>(&package_path)?;
        Ok(())
    })
    .with_string_ids(candidates)
}

diagnostic_family! {
    CROSS_MODULE_IMPORT_NOT_EXPORTED {
        internal: 4015,
        stable: "MOTH-IMPORT-0015",
        category: DiagnosticCategory::Import,
        severity: DiagnosticSeverity::Error,
        title: "Cross-module dependency not exported",
        facts: [symbol_path: PathFact],
        labels: [],
        extra: None,
        ctor: generated cross_module_import_not_exported,
        view: CrossModuleImportNotExportedView,
        render: render_cross_module_import_not_exported,
    }
}

diagnostic_family! {
    INVALID_IMPORT_PATH {
        internal: 4016,
        stable: "MOTH-IMPORT-0016",
        category: DiagnosticCategory::Import,
        severity: DiagnosticSeverity::Error,
        title: "Invalid dependency path",
        facts: [
            path: PathFact,
            reason: UnitFact<InvalidImportPathCode>,
            provided: OptStringFact,
            expected: OptStringFact,
        ],
        labels: [],
        extra: None,
        ctor: manual,
        reason_key: reason,
        view: InvalidImportPathView,
        render: render_invalid_import_path,
    }
}

/// Stores an invalid path reason code and its optional case-mismatch names.
pub(crate) fn invalid_import_path(
    path: PathId,
    reason: InvalidImportPathReason,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let (reason, provided, expected) = InvalidImportPathCode::split(&reason);
    DiagnosticDraft::with_facts(&INVALID_IMPORT_PATH, span, |cursor| {
        cursor.push::<PathFact>(&path)?;
        cursor.push::<UnitFact<InvalidImportPathCode>>(&reason)?;
        cursor.push::<OptStringFact>(&provided)?;
        cursor.push::<OptStringFact>(&expected)?;
        Ok(())
    })
}

diagnostic_family! {
    INVALID_WAT_MODULE {
        internal: 4031,
        stable: "MOTH-IMPORT-0031",
        category: DiagnosticCategory::Import,
        severity: DiagnosticSeverity::Error,
        title: "External WAT module rejected",
        facts: [path: PathFact, reason: UnitFact<InvalidWatModuleCode>, detail: StringFact],
        labels: [LabelMessageCode::EXTERNAL_IMPORT_SITE],
        extra: None,
        ctor: generated invalid_wat_module,
        reason_key: reason,
        view: InvalidWatModuleView,
        render: render_invalid_wat_module,
    }
}

/// Stores one typed invalid external-module reason and its source sites.
///
/// WHAT: the reason code and binding shape occupy typed fact words, while the primary authored
///       range and its optional related sites travel as exact spans.
/// WHY: annotation-binding failures must keep their structured facts instead of collapsing to a
///      prose parser detail, and their JavaScript ranges must render in the provider-owned file.
pub(crate) fn invalid_external_module(
    path: PathId,
    reason: InvalidExternalModuleReason,
    sites: InvalidExternalModuleSites,
) -> DiagnosticDraft {
    let columns = InvalidExternalModuleCode::split(&reason);
    let draft = DiagnosticDraft::with_facts(&INVALID_EXTERNAL_MODULE, sites.primary, |cursor| {
        cursor.push::<PathFact>(&path)?;
        cursor.push::<UnitFact<InvalidExternalModuleCode>>(&columns.code)?;
        cursor.push::<OptUnitFact<ExternalJsBindingShape>>(&columns.binding)?;
        Ok(())
    })
    .with_string_ids(columns.strings);

    let draft = match sites.declaration {
        Some(declaration) => draft.with_label(
            Some(declaration),
            Some(LabelDraftMessage::MissingExportDeclaration),
        ),
        None => draft,
    };
    match sites.import_site {
        Some(import_site) => draft.with_label(
            Some(import_site),
            Some(LabelDraftMessage::ExternalImportSite),
        ),
        None => draft,
    }
}

diagnostic_family! {
    DIRECT_SYMBOL_PATH_IMPORT {
        internal: 4017,
        stable: "MOTH-IMPORT-0017",
        category: DiagnosticCategory::Import,
        severity: DiagnosticSeverity::Error,
        title: "Direct symbol dependency path",
        facts: [path: PathFact],
        labels: [],
        extra: None,
        ctor: generated direct_symbol_path_import,
        view: DirectSymbolPathImportView,
        render: render_direct_symbol_path_import,
    }
}
diagnostic_family! {
    INVALID_NAMESPACE_DEFAULT_NAME {
        internal: 4018,
        stable: "MOTH-IMPORT-0018",
        category: DiagnosticCategory::Import,
        severity: DiagnosticSeverity::Error,
        title: "Invalid namespace default name",
        facts: [path: PathFact],
        labels: [],
        extra: None,
        ctor: generated invalid_namespace_default_name,
        view: InvalidNamespaceDefaultNameView,
        render: render_invalid_namespace_default_name,
    }
}

diagnostic_family! {
    DUPLICATE_IMPORT_SURFACE_MEMBER {
        internal: 4019,
        stable: "MOTH-IMPORT-0019",
        category: DiagnosticCategory::Import,
        severity: DiagnosticSeverity::Error,
        title: "Duplicate dependency surface member",
        facts: [surface_path: PathFact, member_name: StringFact],
        labels: [],
        extra: None,
        ctor: generated duplicate_import_surface_member,
        view: DuplicateImportSurfaceMemberView,
        render: render_duplicate_import_surface_member,
    }
}

diagnostic_family! {
    EXPLICIT_MOTH_EXTENSION {
        internal: 4020,
        stable: "MOTH-IMPORT-0020",
        category: DiagnosticCategory::Import,
        severity: DiagnosticSeverity::Error,
        title: "Explicit .moth extension in dependency",
        facts: [path: PathFact],
        labels: [],
        extra: None,
        ctor: generated explicit_moth_extension,
        view: ExplicitMothExtensionView,
        render: render_explicit_moth_extension,
    }
}

diagnostic_family! {
    UNSUPPORTED_EXTERNAL_EXTENSION {
        internal: 4021,
        stable: "MOTH-IMPORT-0021",
        category: DiagnosticCategory::Import,
        severity: DiagnosticSeverity::Error,
        title: "Unsupported external file dependency extension",
        facts: [path: PathFact, extension: StringFact],
        labels: [],
        extra: None,
        ctor: generated unsupported_external_extension,
        view: UnsupportedExternalExtensionView,
        render: render_unsupported_external_extension,
    }
}

diagnostic_family! {
    INVALID_EXTERNAL_MODULE {
        internal: 4022,
        stable: "MOTH-IMPORT-0022",
        category: DiagnosticCategory::Import,
        severity: DiagnosticSeverity::Error,
        title: "Invalid external JS module",
        facts: [
            path: PathFact,
            reason_code: UnitFact<InvalidExternalModuleCode>,
            binding: OptUnitFact<ExternalJsBindingShape>,
        ],
        labels: [
            LabelMessageCode::MISSING_EXPORT_DECLARATION,
            LabelMessageCode::EXTERNAL_IMPORT_SITE,
        ],
        extra: StringIds,
        ctor: manual,
        reason_key: reason_code,
        view: InvalidExternalModuleView,
        render: render_invalid_external_module,
    }
}

diagnostic_family! {
    EXPLICIT_SOURCE_EXTENSION {
        internal: 4024,
        stable: "MOTH-IMPORT-0024",
        category: DiagnosticCategory::Import,
        severity: DiagnosticSeverity::Error,
        title: "Explicit source extension in dependency",
        facts: [path: PathFact, extension: StringFact],
        labels: [],
        extra: None,
        ctor: generated explicit_source_extension,
        view: ExplicitSourceExtensionView,
        render: render_explicit_source_extension,
    }
}

diagnostic_family! {
    UNSUPPORTED_SOURCE_FILE_KIND {
        internal: 4025,
        stable: "MOTH-IMPORT-0025",
        category: DiagnosticCategory::Import,
        severity: DiagnosticSeverity::Error,
        title: "Unsupported source file kind",
        facts: [path: PathFact, extension: StringFact],
        labels: [],
        extra: None,
        ctor: generated unsupported_source_file_kind,
        view: UnsupportedSourceFileKindView,
        render: render_unsupported_source_file_kind,
    }
}

diagnostic_family! {
    INVALID_SOURCE_FILE_ENTRY {
        internal: 4026,
        stable: "MOTH-IMPORT-0026",
        category: DiagnosticCategory::Import,
        severity: DiagnosticSeverity::Error,
        title: "Source file kind cannot be used as an entry",
        facts: [path: PathFact, extension: StringFact],
        labels: [],
        extra: None,
        ctor: generated invalid_source_file_entry,
        view: InvalidSourceFileEntryView,
        render: render_invalid_source_file_entry,
    }
}

diagnostic_family! {
    DUPLICATE_MOTH_TEMPLATE_INPUT_PATH {
        internal: 4028,
        stable: "MOTH-IMPORT-0028",
        category: DiagnosticCategory::Import,
        severity: DiagnosticSeverity::Error,
        title: "Duplicate Moth template input path",
        facts: [path: PathFact],
        labels: [],
        extra: None,
        ctor: manual,
        view: DuplicateMothTemplateInputPathView,
        render: render_duplicate_moth_template_input_path,
    }
}

/// Stores a duplicate Moth template input path and its message-less label.
#[cfg(test)]
pub(crate) fn duplicate_moth_template_input_path(
    path: PathId,
    first_span: Option<SourceSpan>,
    duplicate_span: Option<SourceSpan>,
) -> DiagnosticDraft {
    duplicate_moth_template_input_path_without_labels(path, duplicate_span)
        .with_label(first_span, None)
}

/// Stores the duplicate path fact before attaching its label.
#[cfg(test)]
fn duplicate_moth_template_input_path_without_labels(
    path: PathId,
    duplicate_span: Option<SourceSpan>,
) -> DiagnosticDraft {
    DiagnosticDraft::with_facts(
        &DUPLICATE_MOTH_TEMPLATE_INPUT_PATH,
        duplicate_span,
        |cursor| {
            cursor.push::<PathFact>(&path)?;
            Ok(())
        },
    )
}

diagnostic_family! {
    MOTH_TEMPLATE_INPUTS_SHARE_NO_COMMON_ANCESTOR {
        internal: 4029,
        stable: "MOTH-IMPORT-0029",
        category: DiagnosticCategory::Import,
        severity: DiagnosticSeverity::Error,
        title: "Moth template inputs share no common ancestor",
        facts: [first_path: PathFact, second_path: PathFact],
        labels: [],
        extra: None,
        ctor: manual,
        view: MothTemplateInputsShareNoCommonAncestorView,
        render: render_moth_template_inputs_share_no_common_ancestor,
    }
}
#[cfg(test)]
pub(crate) fn moth_template_inputs_share_no_common_ancestor(
    first_path: PathId,
    second_path: PathId,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    DiagnosticDraft::with_facts(
        &MOTH_TEMPLATE_INPUTS_SHARE_NO_COMMON_ANCESTOR,
        span,
        |cursor| {
            cursor.push::<PathFact>(&first_path)?;
            cursor.push::<PathFact>(&second_path)?;
            Ok(())
        },
    )
}

diagnostic_family! {
    ROOT_LOCAL_DECLARATION_NOT_VISIBLE {
        internal: 4030,
        stable: "MOTH-IMPORT-0030",
        category: DiagnosticCategory::Import,
        severity: DiagnosticSeverity::Error,
        title: "Root-local declaration is not visible",
        facts: [
            symbol_path: PathFact,
            root_role: UnitFact<RootLocalDeclarationRole>,
            root_file: PathFact,
        ],
        labels: [LabelMessageCode::ROOT_LOCAL_DECLARATION_SITE],
        extra: None,
        ctor: manual,
        view: RootLocalDeclarationNotVisibleView,
        render: render_root_local_declaration_not_visible,
    }
}

/// Stores a cross-file read of a declaration authored in an active root file.
///
/// WHAT: the consumer clause span is primary and the authored declaration span becomes the
///       related root-local site when available.
/// WHY: root-local isolation must name both the forbidden read and the declaration it tried to
///      reach instead of falling back to an import or an internal panic.
pub(crate) fn root_local_declaration_not_visible(
    symbol_path: PathId,
    root_role: RootLocalDeclarationRole,
    root_file: PathId,
    consumer_span: Option<SourceSpan>,
    declaration_span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let draft = DiagnosticDraft::with_facts(
        &ROOT_LOCAL_DECLARATION_NOT_VISIBLE,
        consumer_span,
        |cursor| {
            cursor.push::<PathFact>(&symbol_path)?;
            cursor.push::<UnitFact<RootLocalDeclarationRole>>(&root_role)?;
            cursor.push::<PathFact>(&root_file)?;
            Ok(())
        },
    );
    match declaration_span {
        Some(span) => draft.with_label(
            Some(span),
            Some(LabelDraftMessage::RootLocalDeclarationSite),
        ),
        None => draft,
    }
}

pub(in crate::compiler_frontend::compiler_messages::diagnostics) const FAMILIES: &[FamilyRow] = &[
    UNUSED_IMPORT,
    MISSING_IMPORT_TARGET,
    AMBIGUOUS_IMPORT_TARGET,
    BARE_FILE_IMPORT,
    DIRECT_SPECIAL_FILE_IMPORT,
    IMPORT_NAME_COLLISION,
    NOT_EXPORTED_BY_SOURCE_FILE,
    NOT_EXPORTED_BY_PUBLIC_SURFACE,
    MISSING_MODULE_ROOT_PUBLIC_SURFACE,
    MISSING_PACKAGE_SYMBOL,
    CROSS_MODULE_IMPORT_NOT_EXPORTED,
    INVALID_IMPORT_PATH,
    DIRECT_SYMBOL_PATH_IMPORT,
    INVALID_NAMESPACE_DEFAULT_NAME,
    DUPLICATE_IMPORT_SURFACE_MEMBER,
    EXPLICIT_MOTH_EXTENSION,
    UNSUPPORTED_EXTERNAL_EXTENSION,
    INVALID_EXTERNAL_MODULE,
    EXPLICIT_SOURCE_EXTENSION,
    UNSUPPORTED_SOURCE_FILE_KIND,
    INVALID_SOURCE_FILE_ENTRY,
    DUPLICATE_MOTH_TEMPLATE_INPUT_PATH,
    MOTH_TEMPLATE_INPUTS_SHARE_NO_COMMON_ANCESTOR,
    ROOT_LOCAL_DECLARATION_NOT_VISIBLE,
    INVALID_WAT_MODULE,
];
