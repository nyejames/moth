use crate::compiler_frontend::execution_constraints::ExecutionConstraint;
use crate::compiler_frontend::symbols::identifier_policy::{
    IdentifierNamingKind, compiler_owned_name_collision, ensure_bindable_name,
    ensure_not_keyword_shadow_identifier, validate_identifier_naming,
};
use crate::compiler_frontend::symbols::string_interning::StringTable;

#[test]
fn constraint_names_are_unbindable_only_in_their_exact_spelling() {
    let mut strings = StringTable::new();
    for constraint in ExecutionConstraint::ALL {
        let name = strings.intern(constraint.name());
        assert!(ensure_bindable_name(name, None, &strings).is_err());
        assert!(compiler_owned_name_collision(name, None, &strings).is_some());
        assert!(
            ensure_not_keyword_shadow_identifier(name, None, &strings).is_ok(),
            "{} is not a lexical keyword, so labels keep ordinary rules",
            constraint.name()
        );
    }

    for spelling in ["not_fail", "NotFail", "_NOT_FAIL", "NOT_FAILS"] {
        let name = strings.intern(spelling);
        assert!(ensure_bindable_name(name, None, &strings).is_ok());
        assert!(compiler_owned_name_collision(name, None, &strings).is_none());
    }
}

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
        ("_café_٢", IdentifierNamingKind::Field, true),
        ("_漢字", IdentifierNamingKind::Field, true),
        ("__café", IdentifierNamingKind::Field, false),
        ("_Café", IdentifierNamingKind::Field, false),
        ("_2fields", IdentifierNamingKind::Field, false),
        ("_", IdentifierNamingKind::Field, false),
        ("_café", IdentifierNamingKind::ValueLike, false),
        ("_DATA", IdentifierNamingKind::Trait, false),
        ("_Data", IdentifierNamingKind::TypeLike, false),
    ] {
        let id = strings.intern(name);
        assert_eq!(
            validate_identifier_naming(id, None, kind, &strings).is_ok(),
            valid,
            "{name:?} in {kind:?}"
        );
    }
}
