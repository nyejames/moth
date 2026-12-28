//! Owns the reserved filesystem name for private publication staging directories.

use std::path::{Component, Path};

pub(super) const STAGING_PREFIX: &str = "_moth-publish-";
pub(super) const STAGING_RANDOM_LEN: usize = 16;
pub(super) const STAGING_SUFFIX: &str = "~";

pub(super) const WINDOWS_STAGING_PREFIX: &str = "_MP";
pub(super) const WINDOWS_STAGING_RANDOM_LEN: usize = 5;
pub(super) const WINDOWS_STAGING_SUFFIX: &str = ".PB~";

/// Match the reserved spelling even after removal, without trusting a path's entry type.
pub(crate) fn is_publication_path(path: &Path) -> bool {
    path.components().any(|component| {
        let Component::Normal(name) = component else {
            return false;
        };
        let name = name.as_encoded_bytes();
        // Both spellings stay reserved on every host, including in imported trees.
        matches_spelling(name, STAGING_PREFIX, STAGING_RANDOM_LEN, STAGING_SUFFIX)
            || matches_spelling(
                name,
                WINDOWS_STAGING_PREFIX,
                WINDOWS_STAGING_RANDOM_LEN,
                WINDOWS_STAGING_SUFFIX,
            )
    })
}

fn matches_spelling(name: &[u8], prefix: &str, random_len: usize, suffix: &str) -> bool {
    if name.len() != prefix.len() + random_len + suffix.len() {
        return false;
    }
    let (name_prefix, rest) = name.split_at(prefix.len());
    let (random, name_suffix) = rest.split_at(random_len);
    name_prefix.eq_ignore_ascii_case(prefix.as_bytes())
        && name_suffix.eq_ignore_ascii_case(suffix.as_bytes())
        && random.iter().all(u8::is_ascii_alphanumeric)
}
