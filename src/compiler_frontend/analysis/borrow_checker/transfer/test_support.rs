use super::{EntryPort, GuardFacts, Lane, ProjectionCongruence, ReplayEntry};

impl<'a> ReplayEntry<'a> {
    pub(in super::super) fn for_test(
        facts: &'a GuardFacts,
        congruence: &'a ProjectionCongruence,
        ports: &'a [EntryPort],
    ) -> Self {
        Self {
            facts,
            congruence,
            ports,
            seeded: Lane::Returning(Default::default()),
            wrappers: Default::default(),
            cells: Default::default(),
            edges: Default::default(),
            allocations: Default::default(),
            views: Default::default(),
            scoped_values: None,
            entry_values: &[],
            value_cells: Default::default(),
        }
    }
}
