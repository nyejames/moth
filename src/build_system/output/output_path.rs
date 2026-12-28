//! Portable output-path parsing, deterministic identity and URL segment encoding.
//!
//! WHAT: owns the portable output-path parsers, the deterministic ASCII-case-folded identity
//! derived from their validated components and RFC 3986 percent-encoding for URL segments.
//! Authored spellings split on both `/` and `\`, while native paths keep their host components and
//! reject a `\` inside one.
//! WHY: output-folder classification, development/release root comparison, destination collision
//! checks and URL rendering must all consume the same validated components rather than each
//! owning a separate lexical parser. `std::path` component classification is host-dependent
//! (Windows prefixes are only recognised on Windows), so every lane handles each host explicitly.
//! A native component carrying a literal `\` is rejected because it has no portable spelling and
//! would otherwise alias a nested path in identities, collision checks and written destinations.

use crate::compiler_frontend::compiler_messages::InvalidOutputFolderReason;
use crate::compiler_frontend::paths::const_paths::is_reserved_windows_name;

use std::fmt::Write as _;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Portable validated relative-path components.
///
/// WHAT: holds the normal components of a validated project-relative path.
/// WHY: the identity key is derived directly from these components, so `dev` and `DEV` compare
/// equal and spelling with either `/` or `\` normalises to the same value.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct PortableRelativePath {
    components: Vec<String>,
}

impl PortableRelativePath {
    pub(crate) fn components(&self) -> &[String] {
        &self.components
    }

    fn from_components(components: Vec<String>) -> Self {
        Self { components }
    }

    pub(crate) fn identity_components(&self) -> Vec<String> {
        self.components
            .iter()
            .map(|component| component.to_ascii_lowercase())
            .collect()
    }

    fn identity_string(&self) -> String {
        self.identity_components().join("/")
    }

    /// Render the validated `/`-joined spelling without reparsing the path.
    ///
    /// This is the portable form for keys and manifest lines. It is never display text: every
    /// component has already passed the output-path rules. URL rendering still percent-encodes
    /// each segment separately.
    pub(crate) fn portable_spelling(&self) -> String {
        self.components.join("/")
    }

    /// Build the deterministic identity of this validated path without reparsing it.
    pub(crate) fn identity(&self) -> OutputPathIdentity {
        OutputPathIdentity(self.identity_string())
    }

    pub(crate) fn to_path_buf(&self) -> PathBuf {
        let mut path = PathBuf::new();
        for component in &self.components {
            path.push(component);
        }
        path
    }
}

/// Case-folded output-path identity.
///
/// WHAT: wraps the deterministic ASCII-lowercased spelling of a validated relative path, used
/// only for equality comparisons.
/// WHY: development and release roots must compare through one stable key that does not depend
/// on host case semantics or separator spelling.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct OutputPathIdentity(String);

impl OutputPathIdentity {
    /// Every directory which a file at this path needs, shortest first.
    pub(crate) fn ancestors(&self) -> impl Iterator<Item = Self> + '_ {
        self.0
            .match_indices('/')
            .map(|(end, _)| Self(self.0[..end].to_owned()))
    }

    pub(crate) fn component_count(&self) -> usize {
        self.0.split('/').count()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DanglingSymlink;

/// Parse a portable relative path on every host.
///
/// Both `/` and `\` are separators. Rejects empty, rooted and platform-prefix spellings as well
/// as authored `.` and `..` segments, without relying on host-dependent `std::path` component
/// classification.
pub(crate) fn parse_relative_path(
    raw: &str,
) -> Result<PortableRelativePath, InvalidOutputFolderReason> {
    if raw.is_empty() {
        return Err(InvalidOutputFolderReason::Empty);
    }
    if raw.starts_with(['/', '\\']) {
        return Err(InvalidOutputFolderReason::AbsolutePath);
    }

    let mut components = Vec::new();
    for segment in raw.split(['/', '\\']) {
        if segment.is_empty() {
            return Err(InvalidOutputFolderReason::Empty);
        }
        if segment.contains(':') {
            return Err(InvalidOutputFolderReason::RootOrPrefix);
        }
        if segment == "." {
            return Err(InvalidOutputFolderReason::CurrentDirectory);
        }
        if segment == ".." {
            return Err(InvalidOutputFolderReason::ParentDirectorySegment);
        }
        if has_invalid_portable_component_spelling(segment) {
            return Err(InvalidOutputFolderReason::InvalidPathComponent);
        }
        components.push(segment.to_owned());
    }

    Ok(PortableRelativePath { components })
}

/// Parse and normalize one directory output root spelling.
///
/// WHAT: validates portable-relative syntax and guarantees the emitted root is hidden from source
/// discovery. A single-component name receives exactly one leading `_`. A multi-component path
/// keeps its authored spelling but must contain at least one `_`-prefixed directory component that
/// encloses the emitted root, so generated content is mechanically excluded from the source tree.
/// WHY: every builder uses the same output-name rule, and normalization must happen once before
/// containment, identity or manifest checks so those consumers see the path that will be written.
/// The transform is idempotent: `_dev` stays `_dev` and `_generated/site` stays unchanged.
pub(crate) fn normalize_directory_output_relative_path(
    raw: &str,
) -> Result<PathBuf, InvalidOutputFolderReason> {
    let portable = parse_relative_path(raw)?;
    let mut components = portable.components().to_vec();

    if components.len() == 1 {
        if !components[0].starts_with('_') {
            components[0].insert(0, '_');
        }
    } else if !components
        .iter()
        .any(|component| component.starts_with('_'))
    {
        return Err(InvalidOutputFolderReason::VisibleDirectoryOutputPath);
    }

    Ok(PortableRelativePath::from_components(components).to_path_buf())
}

/// Percent-encode one URL path segment according to RFC 3986.
///
/// Unreserved ASCII bytes remain readable; every other UTF-8 byte is emitted as an uppercase
/// percent escape. URL spelling deliberately preserves authored character case.
pub(crate) fn percent_encode_url_segment(segment: &str) -> String {
    percent_encode_url(segment, false)
}

/// Percent-encode a decoded URL path, preserving slash separators.
pub(crate) fn percent_encode_url_path(path: &str) -> String {
    percent_encode_url(path, true)
}

fn percent_encode_url(text: &str, preserve_slashes: bool) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'.' | b'_' | b'~')
            || (preserve_slashes && byte == b'/')
        {
            encoded.push(byte as char);
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

/// Reject names that Windows normalises, reserves or cannot represent safely.
///
/// WHAT: applies the strictest common component rules on every host.
/// WHY: a manifest or output batch prepared on Unix must remain unambiguous when consumed on
/// Windows, where trailing dots/spaces, device basenames and reserved characters have aliases.
fn has_invalid_portable_component_spelling(component: &str) -> bool {
    component.ends_with('.')
        || component.ends_with(' ')
        || component.chars().any(|character| {
            character.is_control() || matches!(character, '<' | '>' | '"' | '|' | '?' | '*')
        })
        || is_reserved_windows_name(component)
}

/// Parse a native project-relative path into portable components.
///
/// WHAT: rejects a `Normal` component whose own UTF-8 text contains `\` before the authored
/// parser can treat that character as a separator.
/// WHY: host components are authoritative directory-entry names. A Unix filename may contain a
/// literal `\`, and re-splitting it would silently alias `a\b` with `a/b` in every identity,
/// collision and writer check. Authored strings keep the both-separator rule in
/// [`parse_relative_path`], which also enforces every remaining component rule.
pub(crate) fn parse_native_relative_path(
    relative: &Path,
) -> Result<PortableRelativePath, InvalidOutputFolderReason> {
    let raw = relative
        .to_str()
        .ok_or(InvalidOutputFolderReason::NonUtf8)?;

    // A leading separator makes the path rooted, not a directory-entry name. Check it before the
    // component scan so a Unix filename such as `\server\share` keeps its AbsolutePath
    // classification instead of the literal-backslash rejection below.
    if raw.starts_with(['/', '\\']) {
        return Err(InvalidOutputFolderReason::AbsolutePath);
    }

    for component in relative.components() {
        let Component::Normal(name) = component else {
            continue;
        };
        if name.to_str().is_some_and(|name| name.contains('\\')) {
            return Err(InvalidOutputFolderReason::InvalidPathComponent);
        }
    }

    parse_relative_path(raw)
}

/// Build the deterministic identity for a project-relative path.
///
/// Returns an error when the path is not a valid portable relative path, so invalid components
/// such as roots, prefixes, parent segments or literal backslash entry names are never silently
/// ignored.
pub(crate) fn output_path_identity(
    relative: &Path,
) -> Result<OutputPathIdentity, InvalidOutputFolderReason> {
    parse_native_relative_path(relative).map(|portable| portable.identity())
}

/// Build the deterministic identity of every component in a project-relative path.
pub(crate) fn output_path_component_identities(
    relative: &Path,
) -> Result<Vec<String>, InvalidOutputFolderReason> {
    parse_native_relative_path(relative).map(|portable| portable.identity_components())
}

/// Yield every strict prefix of a portable output-path component identity.
///
/// WHAT: returns the leading component slices of `identity`, shortest first, excluding the full
/// identity.
/// WHY: file/descendant conflicts are decided from the same case-folded prefixes whether the
/// caller compares two recorded artefacts or indexes prepared writer destinations.
pub(crate) fn component_identity_prefixes(identity: &[String]) -> impl Iterator<Item = &[String]> {
    (1..identity.len()).map(move |length| &identity[..length])
}

/// Check whether a normalized relative path begins with a case-folded reserved component.
pub(crate) fn path_starts_with_component_identity(
    relative: &Path,
    reserved_component: &Path,
) -> bool {
    let Ok(relative_components) = output_path_component_identities(relative) else {
        return false;
    };
    let Ok(reserved_components) = output_path_component_identities(reserved_component) else {
        return false;
    };
    let Some(first_component) = relative_components.first() else {
        return false;
    };
    let Some(reserved_component) = reserved_components.first() else {
        return false;
    };

    first_component == reserved_component
}

/// Normalize a portable relative path into the host path representation used for filesystem IO.
///
/// Rejects a native component containing a literal `\` rather than reinterpreting it as a
/// separator, so the emitted destination always matches the host filename the caller supplied.
pub(crate) fn normalize_relative_path(
    relative: &Path,
) -> Result<PathBuf, InvalidOutputFolderReason> {
    parse_native_relative_path(relative).map(|portable| portable.to_path_buf())
}

/// Check whether a filesystem-relative path can be serialized and parsed without changing it.
pub(crate) fn is_lossless_portable_relative_path(relative: &Path) -> bool {
    let Some(spelling) = relative.to_str() else {
        return false;
    };
    if spelling.contains(['\r', '\n']) {
        return false;
    }

    normalize_relative_path(relative)
        .map(|normalized| normalized == relative)
        .unwrap_or(false)
}

/// Canonicalize a path when it exists, or canonicalize its nearest existing ancestor and retain
/// the missing suffix.
fn canonicalize_or_nearest_ancestor(path: &Path) -> PathBuf {
    if let Ok(canonical) = fs::canonicalize(path) {
        return canonical;
    }

    let mut ancestor = path.to_path_buf();
    while let Some(parent) = ancestor.parent() {
        if let Ok(canonical) = fs::canonicalize(parent) {
            let suffix = path.strip_prefix(parent).unwrap_or(Path::new(""));
            return canonical.join(suffix);
        }
        ancestor = parent.to_path_buf();
    }

    path.to_path_buf()
}

/// Canonicalize an output path after rejecting dangling symlink components.
///
/// WHAT: follows every existing symlink component before applying nearest-ancestor fallback.
/// WHY: a dangling alias can become resolvable after an earlier output is emitted, so treating it
/// as an ordinary missing suffix would make preflight disagree with emission.
pub(crate) fn canonicalize_output_path(path: &Path) -> Result<PathBuf, DanglingSymlink> {
    inspect_existing_path_components_from(Path::new(""), path)?.without_blocker()?;
    Ok(canonicalize_or_nearest_ancestor(path))
}

/// Check whether an output path contains an existing symlink component.
pub(crate) fn relative_path_contains_symlink_component(
    output_root: &Path,
    relative_path: &Path,
) -> Result<bool, DanglingSymlink> {
    inspect_existing_path_components_from(output_root, relative_path)?.without_blocker()
}

/// A regular file can block an otherwise valid child claim. Only the
/// writer can defer that conflict until it has checked manifest ownership.
#[derive(Default)]
pub(super) struct Components {
    pub(super) linked: bool,
    pub(super) file_ancestor: Option<PathBuf>,
}

impl Components {
    fn without_blocker(self) -> Result<bool, DanglingSymlink> {
        if self.file_ancestor.is_some() {
            return Err(DanglingSymlink);
        }
        Ok(self.linked)
    }
}

pub(super) fn resolve_destination(
    root: &Path,
    relative: &Path,
) -> Result<(PathBuf, Components), DanglingSymlink> {
    let mut inspected = inspect_existing_path_components_from(root, relative)?;
    let path = root.join(relative);
    let canonical = if let Some(blocker) = &mut inspected.file_ancestor {
        if inspected.linked {
            return Err(DanglingSymlink);
        }
        let suffix = path
            .strip_prefix(&*blocker)
            .expect("component of this path");
        *blocker = fs::canonicalize(&*blocker).map_err(|_| DanglingSymlink)?;
        blocker.join(suffix)
    } else {
        canonicalize_or_nearest_ancestor(&path)
    };
    Ok((canonical, inspected))
}

pub(super) fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    metadata.is_symlink()
}

fn inspect_existing_path_components_from(
    initial_path: &Path,
    path_suffix: &Path,
) -> Result<Components, DanglingSymlink> {
    let mut component_path = initial_path.to_path_buf();
    let mut inspected = Components::default();
    let mut components = path_suffix.components().peekable();
    while let Some(component) = components.next() {
        // A prefix such as `\\?\C:` or `\\server\share` and the root separator anchor the path
        // rather than naming a directory entry. Probing a bare verbatim drive prefix opens the
        // volume device, which fails and would misclassify every canonical Windows root.
        if matches!(component, Component::Prefix(_) | Component::RootDir) {
            component_path.push(component.as_os_str());
            continue;
        }

        component_path.push(component.as_os_str());
        match fs::symlink_metadata(&component_path) {
            Ok(metadata) if is_link(&metadata) => {
                inspected.linked = true;
                fs::canonicalize(&component_path).map_err(|_| DanglingSymlink)?;
            }
            Ok(metadata) if metadata.is_file() && components.peek().is_some() => {
                inspected.file_ancestor = Some(component_path);
                break;
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(DanglingSymlink),
        }
    }
    Ok(inspected)
}
