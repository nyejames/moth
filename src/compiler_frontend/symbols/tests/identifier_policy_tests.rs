use crate::compiler_frontend::symbols::identifier_policy::{
    IdentifierNamingKind, validate_identifier_naming,
};
use crate::compiler_frontend::symbols::string_interning::StringTable;

#[test]
fn naming_categories_accept_uncased_letters_and_reject_wrong_case() {
    let mut strings = StringTable::new();
    for (name, kind, valid) in [
        ("User", IdentifierNamingKind::TypeLike, true),
        ("漢Éclair2", IdentifierNamingKind::TypeLike, true),
        ("漢字", IdentifierNamingKind::TypeLike, true),
        ("漢éclair", IdentifierNamingKind::TypeLike, false),
        ("ǅungla", IdentifierNamingKind::TypeLike, false),
        ("User_Name", IdentifierNamingKind::TypeLike, false),
        ("café_٢", IdentifierNamingKind::ValueLike, true),
        ("漢字_٢", IdentifierNamingKind::ValueLike, true),
        ("Café", IdentifierNamingKind::ValueLike, false),
        ("ǅ", IdentifierNamingKind::ValueLike, false),
        ("__", IdentifierNamingKind::ValueLike, false),
        ("É_CONST_٢", IdentifierNamingKind::Trait, true),
        ("漢字", IdentifierNamingKind::Trait, true),
        ("É_Const", IdentifierNamingKind::Trait, false),
        ("ǅ", IdentifierNamingKind::Trait, false),
        ("_٢", IdentifierNamingKind::Trait, false),
    ] {
        let id = strings.intern(name);
        assert_eq!(
            validate_identifier_naming(id, None, kind, &strings).is_ok(),
            valid,
            "{name:?} in {kind:?}"
        );
    }
}
