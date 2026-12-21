//! Source and site identities local to one runtime slot application.

/// Stable ID for a contribution source accumulator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct RuntimeSlotContributionSourceId(pub(crate) usize);

/// Stable ID for a wrapper placeholder occurrence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RuntimeSlotSiteId(pub(crate) usize);
