//! Checks built-in directive classifications, head compatibility and
//! diagnostic suggestions. Structural slot keywords stay outside the registry.

use super::*;

#[test]
fn supported_directives_for_diagnostic_uses_stable_registry_order() {
    let registry = StyleDirectiveRegistry::built_ins();

    assert_eq!(
        registry.supported_directives_for_diagnostic(DirectiveOccurrence::TemplateHead),
        "'$note', '$raw', '$md', '$html', '$css', '$escape_html', '$code'"
    );
}

#[test]
fn structural_slot_forms_are_not_registered_directives() {
    let registry = StyleDirectiveRegistry::built_ins();

    // `from`, `in` and `if from` are template-head keywords; the retired `$slot`,
    // `$supplied`, `$in`, `$before`, `$after` and `$fresh` spellings have no
    // registry entry or alias.
    for name in [
        "slot", "supplied", "in", "before", "after", "fresh", "from", "if from",
    ] {
        assert!(
            registry.find(name).is_none(),
            "'{name}' must not be a registered directive"
        );
    }
}

#[test]
fn diagnostic_suggestions_are_limited_to_the_occurrence() {
    let registry = StyleDirectiveRegistry::built_ins();

    assert_eq!(
        registry.supported_directives_for_diagnostic(DirectiveOccurrence::Source),
        "'$export', '$config', '$doc', '$todo', '$region', '$runtime', '$fast_math'",
        "a source position must not suggest template-only directives"
    );
    assert!(
        !registry
            .supported_directives_for_diagnostic(DirectiveOccurrence::TemplateHead)
            .contains("$config"),
        "a template head must not suggest the source modifier"
    );
    assert!(
        !registry
            .supported_directives_for_diagnostic(DirectiveOccurrence::TemplateHead)
            .contains("$export"),
        "a template head must not suggest the source modifier"
    );
}

#[test]
fn export_and_config_are_source_modifiers() {
    let built_ins = StyleDirectiveRegistry::built_ins();

    let export = built_ins
        .find("export")
        .expect("missing '$export' directive");
    assert!(matches!(
        export.kind,
        StyleDirectiveKind::SourceModifier {
            kind: SourceDirectiveKind::Export,
            operand: SourceModifierOperand::OptionalPublicRoute,
        }
    ));

    let config = built_ins
        .find("config")
        .expect("missing '$config' directive");
    assert!(matches!(
        config.kind,
        StyleDirectiveKind::SourceModifier {
            kind: SourceDirectiveKind::Config,
            operand: SourceModifierOperand::None,
        }
    ));

    for template_directive in ["note", "raw", "md", "html", "css", "escape_html", "code"] {
        let directive = built_ins
            .find(template_directive)
            .unwrap_or_else(|| panic!("missing '${template_directive}' directive"));
        assert!(source_modifier_contract(directive).is_none());
    }
}

#[test]
fn fast_math_is_a_parameterless_source_modifier() {
    let built_ins = StyleDirectiveRegistry::built_ins();
    let directive = built_ins
        .find("fast_math")
        .expect("missing '$fast_math' directive");
    assert!(matches!(
        directive.kind,
        StyleDirectiveKind::SourceModifier {
            kind: SourceDirectiveKind::FastMath,
            operand: SourceModifierOperand::None,
        }
    ));
}

#[test]
fn frontend_built_ins_have_expected_classification() {
    let built_ins = StyleDirectiveRegistry::built_ins();

    for required in ["note", "raw"] {
        let directive = built_ins
            .find(required)
            .unwrap_or_else(|| panic!("missing core built-in directive '{required}'"));
        assert!(matches!(directive.kind, StyleDirectiveKind::Core(_)));
    }

    for source_directive in ["doc", "todo"] {
        let directive = built_ins
            .find(source_directive)
            .unwrap_or_else(|| panic!("missing source directive '${source_directive}'"));
        assert!(matches!(
            directive.kind,
            StyleDirectiveKind::SourceModifier {
                operand: SourceModifierOperand::RequiredSingleString,
                ..
            }
        ));
    }

    for handler_directive in ["md", "html", "css", "escape_html", "code"] {
        let directive = built_ins
            .find(handler_directive)
            .unwrap_or_else(|| panic!("missing frontend-owned '${handler_directive}' directive"));
        assert!(matches!(directive.kind, StyleDirectiveKind::Handler(_)));
    }
}

#[test]
fn frontend_built_in_head_compatibility_profiles_match_contract() {
    let built_ins = StyleDirectiveRegistry::built_ins();

    let slot = TemplateHeadCompatibility::slot_declaration();
    assert_eq!(
        slot.presence_tags,
        TemplateHeadTag::MEANINGFUL_ITEM | TemplateHeadTag::SLOT_DECLARATION
    );
    assert_eq!(slot.required_absent_tags, TemplateHeadTag::MEANINGFUL_ITEM);
    assert_eq!(slot.blocks_future_tags, TemplateHeadTag::MEANINGFUL_ITEM);
    assert_eq!(
        slot.conflict_reason,
        Some(TemplateHeadConflictReason::SlotDeclarationMustBeExclusive)
    );

    assert_eq!(
        TemplateHeadCompatibility::insert_directive(),
        TemplateHeadCompatibility::blocks_same(
            TemplateHeadTag::INSERT_DIRECTIVE,
            TemplateHeadConflictReason::DuplicateExclusiveDirective,
        )
    );

    // A guard may follow a formatter, but nothing may follow the guard.
    let guard = TemplateHeadCompatibility::presence_guard();
    let formatter = built_ins
        .find("md")
        .expect("missing '$md' directive")
        .head_compatibility
        .presence_tags;
    assert!(!guard.required_absent_tags.intersects(formatter));
    assert!(guard.blocks_future_tags.intersects(formatter));
    assert_eq!(
        guard.conflict_reason,
        Some(TemplateHeadConflictReason::PresenceGuardMustBeExclusive)
    );

    let note = built_ins.find("note").expect("missing '$note' directive");
    assert_eq!(
        note.head_compatibility.presence_tags,
        TemplateHeadTag::MEANINGFUL_ITEM | TemplateHeadTag::COMMENT_DIRECTIVE
    );
    assert_eq!(
        note.head_compatibility.required_absent_tags,
        TemplateHeadTag::MEANINGFUL_ITEM
    );
    assert_eq!(
        note.head_compatibility.blocks_future_tags,
        TemplateHeadTag::MEANINGFUL_ITEM
    );
    assert_eq!(
        note.head_compatibility.conflict_reason,
        Some(TemplateHeadConflictReason::DiscardedCommentDirectiveMustBeOnlyMeaningfulItem)
    );

    for formatter_directive in ["md", "raw", "html", "css", "escape_html", "code"] {
        let directive = built_ins
            .find(formatter_directive)
            .unwrap_or_else(|| panic!("missing '${formatter_directive}' directive"));
        assert!(
            directive
                .head_compatibility
                .presence_tags
                .intersects(TemplateHeadTag::FORMATTER_DIRECTIVE)
        );
        assert_eq!(
            directive.head_compatibility.blocks_future_tags,
            TemplateHeadTag::FORMATTER_DIRECTIVE
        );
        assert_eq!(
            directive.head_compatibility.conflict_reason,
            Some(TemplateHeadConflictReason::MultipleFormatters)
        );
    }
}
