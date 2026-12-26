//! Predefined record types.
//!
//! One table describes the fields of `Error`, `File` and the anonymous metadata record `File`
//! declares. Header preparation reads it to reserve and declare the visible names, AST registration
//! turns each row into an ordinary nominal and interface validation follows the same fields.

use super::error_type::{ERROR_FIELD_CODE, ERROR_FIELD_MESSAGE, ERROR_TYPE_NAME};
use crate::compiler_frontend::ast::ast_nodes::{Declaration, DeclarationShell, DeclarationValue};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::datatypes::builtin_type_ids;
use crate::compiler_frontend::folded_value::PublicFoldedValue;
use crate::compiler_frontend::headers::module_symbols::ModuleSymbols;
use crate::compiler_frontend::paths::file_selection::FileView;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};
use std::sync::LazyLock;

pub(crate) const FILE_TYPE_NAME: &str = "File";
const FILE_FIELD_METADATA: &str = "metadata";

/// Predefined records in registration order, so a record follows the types of its fields.
pub(crate) const BUILTIN_RECORDS: [CanonicalBuiltinType; 3] = [
    CanonicalBuiltinType::Error,
    CanonicalBuiltinType::FileMetadata,
    CanonicalBuiltinType::File,
];

const VISIBLE_TYPE_NAMES: [&str; 2] = [ERROR_TYPE_NAME, FILE_TYPE_NAME];

pub(crate) struct BuiltinRecordField {
    pub(crate) name: &'static str,
    pub(crate) ty: CanonicalTypeIdentity,
    pub(crate) default: Option<PublicFoldedValue>,
}

impl BuiltinRecordField {
    fn required(name: &'static str, ty: CanonicalTypeIdentity) -> Self {
        Self {
            name,
            ty,
            default: None,
        }
    }
}

/// Declaration order also defines the ordinals of shared call-summary field selectors.
static ERROR_FIELDS: LazyLock<[BuiltinRecordField; 2]> = LazyLock::new(|| {
    [
        BuiltinRecordField::required(ERROR_FIELD_MESSAGE, CanonicalTypeIdentity::string()),
        BuiltinRecordField {
            name: ERROR_FIELD_CODE,
            ty: CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::FixedScalar(FixedScalar::U32)),
            default: Some(PublicFoldedValue::FixedScalar(
                FixedScalarValue::unsigned(FixedScalar::U32, 0).expect("zero is a U32 value"),
            )),
        },
    ]
});

static FILE_METADATA_FIELDS: LazyLock<[BuiltinRecordField; 4]> = LazyLock::new(|| {
    ["name", "stem", "extension", "path"]
        .map(|name| BuiltinRecordField::required(name, CanonicalTypeIdentity::string()))
});

static FILE_FIELDS: LazyLock<Vec<BuiltinRecordField>> = LazyLock::new(|| {
    let mut fields = vec![BuiltinRecordField::required(
        FILE_FIELD_METADATA,
        CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::FileMetadata),
    )];
    fields.extend(FileView::ALL.map(|view| {
        let bytes = || CanonicalTypeIdentity::Collection {
            element: Box::new(CanonicalTypeIdentity::Builtin(
                CanonicalBuiltinType::FixedScalar(FixedScalar::Byte),
            )),
            fixed_capacity: None,
        };
        let (name, ty) = match view {
            FileView::Url => ("url", CanonicalTypeIdentity::string()),
            FileView::Content => ("content", CanonicalTypeIdentity::string()),
            FileView::Utf8 => ("utf8", CanonicalTypeIdentity::string()),
            FileView::Bytes => ("bytes", bytes()),
        };
        BuiltinRecordField {
            name,
            ty: CanonicalTypeIdentity::Option(Box::new(ty)),
            default: Some(PublicFoldedValue::OptionNone),
        }
    }));
    fields
});

/// The declared fields of a predefined record, or `None` for a type with no fields of its own.
pub(crate) fn builtin_record_fields(
    builtin: CanonicalBuiltinType,
) -> Option<&'static [BuiltinRecordField]> {
    match builtin {
        CanonicalBuiltinType::Error => Some(&*ERROR_FIELDS),
        CanonicalBuiltinType::File => Some(&*FILE_FIELDS),
        CanonicalBuiltinType::FileMetadata => Some(&*FILE_METADATA_FIELDS),
        CanonicalBuiltinType::Bool
        | CanonicalBuiltinType::Char
        | CanonicalBuiltinType::Range
        | CanonicalBuiltinType::None
        | CanonicalBuiltinType::FixedScalar(_)
        | CanonicalBuiltinType::Number(_) => None,
    }
}

pub(crate) fn is_reserved_builtin_symbol(name: &str) -> bool {
    VISIBLE_TYPE_NAMES.contains(&name)
}

/// The declaration path of one predefined record. An anonymous field type is addressed through the
/// field that declares it, as in authored types.
pub(crate) fn builtin_record_path(
    builtin: CanonicalBuiltinType,
    path_fork: &mut PathInternerFork,
    string_table: &mut StringTable,
) -> PathId {
    let (owner, field) = match builtin {
        CanonicalBuiltinType::FileMetadata => (FILE_TYPE_NAME, Some(FILE_FIELD_METADATA)),
        CanonicalBuiltinType::File => (FILE_TYPE_NAME, None),
        _ => (ERROR_TYPE_NAME, None),
    };
    let owner = path_fork
        .try_intern_portable_path(owner, string_table)
        .expect("a predefined type path must fit the path table");
    match field {
        Some(field) => path_fork
            .try_intern_child(owner, string_table.intern(field))
            .expect("a predefined type path must fit the path table"),
        None => owner,
    }
}

/// The name and declaration path of each predefined type that source can name.
pub(crate) fn visible_builtin_types(
    path_fork: &mut PathInternerFork,
    string_table: &mut StringTable,
) -> [(StringId, PathId); 2] {
    VISIBLE_TYPE_NAMES.map(|name| {
        let path = path_fork
            .try_intern_portable_path(name, string_table)
            .expect("a predefined type path must fit the path table");
        (string_table.intern(name), path)
    })
}

/// Declare the visible predefined types and return their unresolved declaration rows.
///
/// AST registration replaces each row once the type exists.
pub(crate) fn declare_builtin_records(
    module_symbols: &mut ModuleSymbols,
    path_fork: &mut PathInternerFork,
    string_table: &mut StringTable,
) -> Vec<Declaration> {
    visible_builtin_types(path_fork, string_table)
        .into_iter()
        .map(|(_, path)| {
            module_symbols.builtin_visible_symbol_paths.insert(path);
            module_symbols
                .nominal_source_by_path
                .insert(path, PathId::ROOT);
            Declaration {
                id: path,
                type_id: builtin_type_ids::NONE,
                type_syntax: None,
                value_mode: ValueMode::ImmutableReference,
                value: DeclarationValue::Shell(DeclarationShell::Custom),
                binding_span: None,
                config_contract: None,
            }
        })
        .collect()
}

#[cfg(test)]
#[path = "tests/record_types_tests.rs"]
mod record_types_tests;
