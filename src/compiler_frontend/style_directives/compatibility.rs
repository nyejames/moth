//! Template-head compatibility tags for style directive parsing.
//!
//! Parser state needs cheap set membership checks while still keeping compatibility policy on
//! directive specs. Named bit tags make combinations clearer than threading many boolean flags
//! through tokenizer and template parsing code.

use crate::compiler_frontend::compiler_messages::TemplateHeadConflictReason;
use std::ops::{BitAnd, BitOr, BitOrAssign};

/// Template-head compatibility tags for directives and other meaningful head items.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TemplateHeadTag(u64);

impl TemplateHeadTag {
    pub const MEANINGFUL_ITEM: Self = Self(1 << 0);
    pub const SLOT_DECLARATION: Self = Self(1 << 1);
    pub const INSERT_DIRECTIVE: Self = Self(1 << 2);
    pub const COMMENT_DIRECTIVE: Self = Self(1 << 3);
    pub const FORMATTER_DIRECTIVE: Self = Self(1 << 4);
    /// A non-directive meaningful item: a value, literal, path, `this` or inlined template.
    pub const EXPRESSION: Self = Self(1 << 5);
    pub const PRESENCE_GUARD: Self = Self(1 << 6);
    /// A trailing `if`/`loop` template control-flow suffix.
    pub const CONTROL_FLOW: Self = Self(1 << 7);

    /// How many one-bit tag slots exist. Every declared tag constant uses one index below this.
    pub const SLOT_COUNT: usize = 8;

    pub const fn empty() -> Self {
        Self(0)
    }

    /// The one-bit tag indices this mask contains, in declaration order.
    pub fn indices(self) -> impl Iterator<Item = usize> {
        (0..Self::SLOT_COUNT).filter(move |index| (self.0 & (1 << index)) != 0)
    }

    pub const fn intersects(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }
}

// Per-tag conflict slots index by bit position, so every declared tag must sit below the
// slot count or a detected conflict could not name its earlier item.
const _: () = assert!(
    matches!(
        (TemplateHeadTag::MEANINGFUL_ITEM.0
            | TemplateHeadTag::SLOT_DECLARATION.0
            | TemplateHeadTag::INSERT_DIRECTIVE.0
            | TemplateHeadTag::COMMENT_DIRECTIVE.0
            | TemplateHeadTag::FORMATTER_DIRECTIVE.0
            | TemplateHeadTag::EXPRESSION.0
            | TemplateHeadTag::PRESENCE_GUARD.0
            | TemplateHeadTag::CONTROL_FLOW.0)
            .checked_shr(TemplateHeadTag::SLOT_COUNT as u32),
        Some(0)
    ),
    "raise TemplateHeadTag::SLOT_COUNT when adding a tag"
);

impl BitOr for TemplateHeadTag {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for TemplateHeadTag {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl BitAnd for TemplateHeadTag {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self::Output {
        Self(self.0 & rhs.0)
    }
}

/// Data-driven template-head compatibility rules attached to each directive spec.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TemplateHeadCompatibility {
    pub presence_tags: TemplateHeadTag,
    pub required_absent_tags: TemplateHeadTag,
    pub blocks_future_tags: TemplateHeadTag,
    /// The semantic rule that rejects a conflicting pair. A specification whose tags can reject
    /// another item must declare one so the diagnostic can name both items and explain the rule.
    pub conflict_reason: Option<TemplateHeadConflictReason>,
}

impl TemplateHeadCompatibility {
    pub fn fully_compatible_meaningful() -> Self {
        Self {
            presence_tags: TemplateHeadTag::MEANINGFUL_ITEM | TemplateHeadTag::EXPRESSION,
            required_absent_tags: TemplateHeadTag::empty(),
            blocks_future_tags: TemplateHeadTag::empty(),
            conflict_reason: None,
        }
    }

    /// The trailing `if`/`loop` suffix as a head item for compatibility checks.
    ///
    /// WHAT: an item whose presence is only [`TemplateHeadTag::CONTROL_FLOW`].
    /// WHY: a suffix is not a value or a directive, but an earlier directive may still forbid
    ///      combining with it, and the conflict renderer must name what arrived.
    pub fn control_flow_suffix() -> Self {
        Self {
            presence_tags: TemplateHeadTag::CONTROL_FLOW,
            required_absent_tags: TemplateHeadTag::empty(),
            blocks_future_tags: TemplateHeadTag::empty(),
            conflict_reason: None,
        }
    }

    pub fn blocks_same(tag: TemplateHeadTag, conflict_reason: TemplateHeadConflictReason) -> Self {
        Self {
            presence_tags: TemplateHeadTag::MEANINGFUL_ITEM | tag,
            required_absent_tags: TemplateHeadTag::empty(),
            blocks_future_tags: tag,
            conflict_reason: Some(conflict_reason),
        }
    }

    /// The `[from ...]` slot declaration as a compatibility item.
    ///
    /// WHAT: a declaration that rejects every other meaningful head item in either order.
    /// WHY: slot declarations are template-head keywords rather than registered formatter
    ///      directives, so the arm needs the same exclusive rule without a registry entry.
    pub fn slot_declaration() -> Self {
        Self {
            presence_tags: TemplateHeadTag::MEANINGFUL_ITEM | TemplateHeadTag::SLOT_DECLARATION,
            required_absent_tags: TemplateHeadTag::MEANINGFUL_ITEM,
            blocks_future_tags: TemplateHeadTag::MEANINGFUL_ITEM,
            conflict_reason: Some(TemplateHeadConflictReason::SlotDeclarationMustBeExclusive),
        }
    }

    /// The `[in ...]` slot insert as a compatibility item.
    pub fn insert_directive() -> Self {
        Self::blocks_same(
            TemplateHeadTag::INSERT_DIRECTIVE,
            TemplateHeadConflictReason::DuplicateExclusiveDirective,
        )
    }

    /// The `[if from ...]` presence guard as a compatibility item.
    ///
    /// WHAT: a guard may follow one formatter directive, but nothing else may precede it and
    ///       nothing may follow it except its own body.
    /// WHY: the guard routes its body from presence, so a trailing formatter or later head item
    ///      has no defined composition order.
    pub fn presence_guard() -> Self {
        Self {
            presence_tags: TemplateHeadTag::MEANINGFUL_ITEM | TemplateHeadTag::PRESENCE_GUARD,
            // A preceding formatter is the one allowed head item.
            required_absent_tags: TemplateHeadTag::EXPRESSION
                | TemplateHeadTag::SLOT_DECLARATION
                | TemplateHeadTag::INSERT_DIRECTIVE
                | TemplateHeadTag::COMMENT_DIRECTIVE
                | TemplateHeadTag::PRESENCE_GUARD
                | TemplateHeadTag::CONTROL_FLOW,
            // Everything after the guard is rejected, including a formatter.
            blocks_future_tags: TemplateHeadTag::MEANINGFUL_ITEM | TemplateHeadTag::CONTROL_FLOW,
            conflict_reason: Some(TemplateHeadConflictReason::PresenceGuardMustBeExclusive),
        }
    }
}
