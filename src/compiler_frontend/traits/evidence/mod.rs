//! Exact requirement matching and retained member selections.

pub(crate) mod diagnostics;
pub(crate) mod environment;
pub(crate) mod requirement_matching;

#[cfg(test)]
mod tests;

pub(crate) use environment::{TraitEvidenceDefinition, TraitEvidenceEnvironment};
pub(crate) use requirement_matching::implies;
