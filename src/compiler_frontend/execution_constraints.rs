//! Compiler-known execution constraints written `must NAME`.
//!
//! WHAT: the closed set of constraint names, the sites where one boundary requires them, the
//!       spanless set a contract carries and the shared classification of an authored name.
//! WHY: callable heads, traits, closure literals and statement prefixes accept the same names with
//!      the same mistakes. A constraint is a guarantee to verify and never selects semantics, so it
//!      stays apart from the `$fast_math` mode and the style-directive registry.

use crate::compiler_frontend::compiler_messages::InvalidConstraintUseReason;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::constraints::invalid_constraint_use;
use crate::compiler_frontend::source::{SourceId, SourceSpan, SourceSpanCover};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};

/// One guarantee the compiler can be asked to verify.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(
    clippy::enum_variant_names,
    reason = "each variant mirrors its authored NOT_ spelling"
)]
pub enum ExecutionConstraint {
    /// No reachable computation uses fast numeric semantics.
    NotUseFastMath,
    /// No recoverable error or Moth-semantic trap escapes.
    NotFail,
    /// The callable never suspends. It applies to whole callables, never to a statement.
    NotSuspend,
}

impl ExecutionConstraint {
    pub(crate) const ALL: [Self; 3] = [Self::NotUseFastMath, Self::NotFail, Self::NotSuspend];

    /// The authored spelling.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::NotUseFastMath => "NOT_USE_FAST_MATH",
            Self::NotFail => "NOT_FAIL",
            Self::NotSuspend => "NOT_SUSPEND",
        }
    }

    /// Match one authored spelling exactly, including its case.
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|constraint| constraint.name() == name)
    }
}

/// One authored `must NAME` after its name has been recognised.
#[derive(Clone, Copy, Debug)]
pub(crate) struct AuthoredConstraint {
    pub(crate) constraint: ExecutionConstraint,
    pub(crate) name_id: StringId,
    /// Covers `must` through the end of the name.
    pub(crate) span: SourceSpan,
}

impl AuthoredConstraint {
    /// Classify the token after one `must`.
    ///
    /// WHAT: `name` is the following symbol and its span, or `None` when another token follows.
    /// WHY: every authored position reports a missing or unknown name in the same way.
    pub(crate) fn classify(
        must_span: SourceSpan,
        name: Option<(StringId, SourceSpan)>,
        string_table: &StringTable,
    ) -> Result<Self, DiagnosticDraft> {
        let Some((name_id, name_span)) = name else {
            return Err(invalid_constraint_use(
                InvalidConstraintUseReason::NameExpected,
                None,
                Some(must_span),
            ));
        };
        // A cover too long to pack inline keeps the `must` span, so the site still starts there.
        let span = SourceSpanCover::between(must_span, name_span)
            .anchor
            .unwrap_or(must_span);
        let Some(constraint) = ExecutionConstraint::from_name(string_table.resolve(name_id)) else {
            return Err(invalid_constraint_use(
                InvalidConstraintUseReason::UnknownConstraint,
                Some(name_id),
                Some(span),
            ));
        };
        Ok(Self {
            constraint,
            name_id,
            span,
        })
    }

    /// Reject this constraint where it was written.
    pub(crate) fn rejected(self, reason: InvalidConstraintUseReason) -> DiagnosticDraft {
        invalid_constraint_use(reason, Some(self.name_id), Some(self.span))
    }
}

/// Diagnose a constraint name written where a type, value or trait belongs.
///
/// WHAT: `reason` names the position. Any other name returns `None`.
/// WHY: failed name lookups ask before reporting an unknown name, so the author learns what the
///      name is and where it goes.
pub(crate) fn misplaced_constraint_name(
    reason: InvalidConstraintUseReason,
    name: StringId,
    span: Option<SourceSpan>,
    string_table: &StringTable,
) -> Option<DiagnosticDraft> {
    ExecutionConstraint::from_name(string_table.resolve(name))
        .map(|_| invalid_constraint_use(reason, Some(name), span))
}

/// The constraints one contract requires, without source sites.
///
/// WHAT: one bit per constraint.
/// WHY: a resolved trait requirement and a public record compare by the guarantees they state.
///      Spans belong to one module's sources, so a contract that crosses a module carries none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct ConstraintSet(u8);

impl ConstraintSet {
    const fn bit(constraint: ExecutionConstraint) -> u8 {
        1 << constraint as u8
    }

    pub(crate) fn contains(self, constraint: ExecutionConstraint) -> bool {
        self.0 & Self::bit(constraint) != 0
    }

    fn insert(&mut self, constraint: ExecutionConstraint) {
        self.0 |= Self::bit(constraint);
    }

    pub(crate) fn iter(self) -> impl Iterator<Item = ExecutionConstraint> {
        ExecutionConstraint::ALL
            .into_iter()
            .filter(move |constraint| self.contains(*constraint))
    }
}

impl FromIterator<ExecutionConstraint> for ConstraintSet {
    fn from_iter<Constraints: IntoIterator<Item = ExecutionConstraint>>(
        constraints: Constraints,
    ) -> Self {
        Self(
            constraints
                .into_iter()
                .fold(0, |bits, constraint| bits | Self::bit(constraint)),
        )
    }
}

/// Constraints written in one place, each with its authored span.
///
/// WHAT: a present span means a `must NAME` states the constraint there.
/// WHY: verification labels each violation at the constraint that failed. A guarantee inherited
///      from an enclosing boundary stays with that boundary, so this set never copies one inwards.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RequiredConstraints {
    not_use_fast_math: Option<SourceSpan>,
    not_fail: Option<SourceSpan>,
    not_suspend: Option<SourceSpan>,
}

impl RequiredConstraints {
    fn slot_mut(&mut self, constraint: ExecutionConstraint) -> &mut Option<SourceSpan> {
        match constraint {
            ExecutionConstraint::NotUseFastMath => &mut self.not_use_fast_math,
            ExecutionConstraint::NotFail => &mut self.not_fail,
            ExecutionConstraint::NotSuspend => &mut self.not_suspend,
        }
    }

    /// Require one authored constraint, returning the earlier span when it is already required.
    pub(crate) fn require(
        &mut self,
        constraint: ExecutionConstraint,
        span: SourceSpan,
    ) -> Result<(), SourceSpan> {
        let slot = self.slot_mut(constraint);
        match *slot {
            Some(earlier) => Err(earlier),
            None => {
                *slot = Some(span);
                Ok(())
            }
        }
    }

    /// Add every constraint `other` requires, keeping this set's own spans.
    pub(crate) fn merge_absent(&mut self, other: &Self) {
        for constraint in ExecutionConstraint::ALL {
            let slot = self.slot_mut(constraint);
            *slot = slot.or(other.span(constraint));
        }
    }

    /// Where `constraint` is written, if it is.
    pub(crate) fn span(&self, constraint: ExecutionConstraint) -> Option<SourceSpan> {
        match constraint {
            ExecutionConstraint::NotUseFastMath => self.not_use_fast_math,
            ExecutionConstraint::NotFail => self.not_fail,
            ExecutionConstraint::NotSuspend => self.not_suspend,
        }
    }

    /// The required constraints without their spans.
    pub(crate) fn set(&self) -> ConstraintSet {
        ExecutionConstraint::ALL
            .into_iter()
            .filter(|constraint| self.span(*constraint).is_some())
            .collect()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.spans().next().is_none()
    }

    /// The span of every constraint in this set.
    pub(crate) fn spans(&self) -> impl Iterator<Item = SourceSpan> + use<> {
        [self.not_use_fast_math, self.not_fail, self.not_suspend]
            .into_iter()
            .flatten()
    }

    /// Move authored spans into a finalised source identity.
    pub(crate) fn rebind_source_identity(&mut self, file_id: SourceId) {
        for span in [
            &mut self.not_use_fast_math,
            &mut self.not_fail,
            &mut self.not_suspend,
        ]
        .into_iter()
        .flatten()
        {
            *span = SourceSpan::new(file_id, span.local());
        }
    }
}

/// What makes one boundary require a constraint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConstraintOrigin {
    /// The boundary states the constraint itself. A conformance may require it too.
    Authored { required_by_trait: bool },
    /// A conformance selected this method for a requirement that states the constraint.
    ///
    /// `trait_span` is the trait's own `must`, absent when another module declares the trait.
    Conformance { trait_span: Option<SourceSpan> },
    /// The closure is passed to a callback parameter that states the constraint.
    ///
    /// `parameter_span` is that parameter's own `must`. It is absent when another module declares
    /// the parameter or when every closure owes the constraint.
    Closure { parameter_span: Option<SourceSpan> },
}

/// Where and why one boundary requires one constraint, as read from its obligations.
///
/// `span` covers the authored `must NAME`, the trait name in the conformance
/// or the closure's opening brace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ConstraintSite {
    pub(crate) span: SourceSpan,
    pub(crate) origin: ConstraintOrigin,
}

/// Every constraint one verified boundary must prove.
///
/// WHAT: one site per constraint, the constraints that a conformance or callback parameter imposes
///       with its own `must` spans, and the authored constraints that a conformance requires as well.
/// WHY: only the records that verification reads can hold an imposed one, so authored syntax stays
///      at one span per constraint. Removing an authored constraint that a trait also requires
///      doesn't lift the guarantee, so the diagnostic has to know.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ConstraintObligations {
    sites: RequiredConstraints,
    imposed: ConstraintSet,
    authored_and_required_by_trait: ConstraintSet,
    imposed_by: RequiredConstraints,
    /// Whether `imposed` comes from a closure's callback parameter rather than from a conformance.
    imposed_by_callback: bool,
}

impl From<RequiredConstraints> for ConstraintObligations {
    fn from(authored: RequiredConstraints) -> Self {
        Self {
            sites: authored,
            ..Self::default()
        }
    }
}

impl ConstraintObligations {
    /// Require `constraint` through a conformance, keeping the site of an earlier requirement.
    pub(crate) fn require_from_conformance(
        &mut self,
        constraint: ExecutionConstraint,
        conformance_span: SourceSpan,
        trait_span: Option<SourceSpan>,
    ) {
        if self.sites.require(constraint, conformance_span).is_ok() {
            self.imposed.insert(constraint);
            *self.imposed_by.slot_mut(constraint) = trait_span;
        } else if !self.imposed.contains(constraint) {
            self.authored_and_required_by_trait.insert(constraint);
        }
    }

    /// The guarantees a closure owes: its own, its parameter's and never suspending.
    pub(crate) fn for_closure(
        authored: RequiredConstraints,
        mut required: ConstraintSet,
        parameter_sites: &RequiredConstraints,
        closure_span: SourceSpan,
    ) -> Self {
        let mut owed = Self {
            sites: authored,
            imposed_by_callback: true,
            ..Self::default()
        };
        required.insert(ExecutionConstraint::NotSuspend);
        for constraint in required.iter() {
            // A closure may repeat a guarantee. Its own `must` stays the reported site, but the
            // parameter still requires it.
            let _ = owed.sites.require(constraint, closure_span);
            owed.imposed.insert(constraint);
            *owed.imposed_by.slot_mut(constraint) = parameter_sites.span(constraint);
        }
        owed
    }

    /// Add the guarantees that conformances require of this method.
    pub(crate) fn add_conformance_obligations(&mut self, owed: &Self) {
        for constraint in owed.imposed.iter() {
            if let Some(span) = owed.sites.span(constraint) {
                self.require_from_conformance(constraint, span, owed.imposed_by.span(constraint));
            }
        }
    }

    /// Where and why this boundary requires `constraint`, if it does.
    pub(crate) fn site(&self, constraint: ExecutionConstraint) -> Option<ConstraintSite> {
        let imposed_by = self.imposed_by.span(constraint);
        let origin = if !self.imposed.contains(constraint) {
            ConstraintOrigin::Authored {
                required_by_trait: self.authored_and_required_by_trait.contains(constraint),
            }
        } else if self.imposed_by_callback {
            ConstraintOrigin::Closure {
                parameter_span: imposed_by,
            }
        } else {
            ConstraintOrigin::Conformance {
                trait_span: imposed_by,
            }
        };
        self.sites
            .span(constraint)
            .map(|span| ConstraintSite { span, origin })
    }

    /// Where this boundary requires `constraint`, if it does.
    pub(crate) fn span(&self, constraint: ExecutionConstraint) -> Option<SourceSpan> {
        self.sites.span(constraint)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.sites.is_empty()
    }
}
