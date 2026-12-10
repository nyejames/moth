//! Owns Moth's public release checks and tag publication.
//!
//! ObVer syntax and numeric comparison belong to the pinned official parser.
//! This module adds only Moth's current prerelease policy and Git checks.

use crate::source_tree::workspace_root;
use obver_parser::Version;
use std::fs;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleaseCheckTarget {
    Candidate,
    Revision(String),
    Tag(String),
}

pub(crate) fn run_release_check(target: ReleaseCheckTarget) -> Result<(), String> {
    let root = workspace_root()?;
    let version = match target {
        ReleaseCheckTarget::Candidate => check_candidate(&root, None)?,
        ReleaseCheckTarget::Revision(revision) => check_candidate(&root, Some(&revision))?,
        ReleaseCheckTarget::Tag(tag) => check_tagged_version(&root, &tag)?,
    };

    println!("Validated Moth release version: {version}");
    Ok(())
}

/// Called after full validation. Recheck the same clean revision and remote
/// history before making an annotated tag. Never force or replace a tag.
pub(crate) fn run_release_tag(revision: &str) -> Result<(), String> {
    let root = workspace_root()?;
    let version = check_candidate(&root, Some(revision))?;
    let tag = format!("v{version}");
    let message = format!("Moth {tag}");

    git_output(&root, &["tag", "-a", &tag, "-m", &message, revision])?;
    let reference = format!("refs/tags/{tag}");
    git_output(&root, &["push", "origin", &reference])?;

    println!("Pushed release tag {tag} at {revision}");
    Ok(())
}

fn check_candidate(root: &Path, revision: Option<&str>) -> Result<Version<'static>, String> {
    if let Some(revision) = revision {
        require_clean_revision(root, revision)?;
    }

    let version = pinned_version(root)?;
    // Read origin directly instead of trusting a possibly stale local tag list.
    let remote = git_output(root, &["ls-remote", "--refs", "--tags", "origin"])?;
    let tags = remote
        .lines()
        .map(|line| {
            line.split_once('\t')
                .and_then(|(_, reference)| reference.strip_prefix("refs/tags/"))
                .ok_or_else(|| format!("Unexpected Git tag reference: {line:?}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    check_history(version, tags.into_iter(), None)?;

    if let Some(revision) = revision {
        require_clean_revision(root, revision)?;
    }

    Ok(version)
}

fn check_tagged_version(root: &Path, tag: &str) -> Result<Version<'static>, String> {
    let version = pinned_version(root)?;
    require_matching_tag(version, tag)?;

    let reference = format!("refs/tags/{tag}^{{commit}}");
    let tagged_revision = git_output(root, &["rev-parse", "--verify", &reference])?;
    let head = git_output(root, &["rev-parse", "--verify", "HEAD"])?;
    if tagged_revision.trim() != head.trim() {
        return Err(format!(
            "Release tag {tag} does not identify the checked-out HEAD"
        ));
    }

    // Release CI fetches all tags. Exclude the tag being checked, not other
    // labels at the same numeric version.
    let tags = git_output(root, &["tag", "--list", "v*"])?;
    check_history(version, tags.lines(), Some(tag))?;
    Ok(version)
}

fn pinned_version(root: &Path) -> Result<Version<'static>, String> {
    let contents = fs::read_to_string(root.join("VERSION"))
        .map_err(|error| format!("Failed to read VERSION: {error}"))?;
    check_version_file(moth::RELEASE_VERSION, &contents)
}

fn check_version_file<'a>(embedded: &'a str, contents: &str) -> Result<Version<'a>, String> {
    let version = prerelease_version(embedded)?;
    if contents != format!("{version}\n") {
        return Err(format!(
            "VERSION must contain exactly '{version}' followed by one newline"
        ));
    }
    Ok(version)
}

fn prerelease_version(input: &str) -> Result<Version<'_>, String> {
    let version = Version::parse(input)
        .map_err(|diagnostic| format!("Invalid ObVer identifier {input:?}: {diagnostic:?}"))?;
    let canonical = version.to_string();
    if canonical != input {
        return Err(format!(
            "Noncanonical ObVer identifier {input:?}; use {canonical}"
        ));
    }

    // Moth is not yet ready to promise a stable public compatibility contract.
    if !matches!(
        version.label(),
        Some("alpha" | "beta" | "rc" | "pre_release")
    ) {
        return Err("Moth releases require an alpha, beta, rc or pre_release label".into());
    }
    if version.month().is_some() || version.micro() != 0 {
        return Err("Moth prereleases currently use YYYY.MINOR-LABEL".into());
    }
    Ok(version)
}

fn require_matching_tag(version: Version<'_>, tag: &str) -> Result<(), String> {
    let expected = format!("v{version}");
    if tag != expected {
        return Err(format!(
            "Release tag {tag:?} must match VERSION ({expected})"
        ));
    }
    Ok(())
}

fn check_history<'a>(
    version: Version<'_>,
    tags: impl Iterator<Item = &'a str>,
    current_tag: Option<&str>,
) -> Result<(), String> {
    let mut latest: Option<Version<'a>> = None;
    for tag in tags {
        if Some(tag) == current_tag {
            continue;
        }
        let Some(identifier) = tag.strip_prefix('v') else {
            continue;
        };
        // Ignore tags outside Moth's canonical prerelease format. Well-formed
        // release tags reserve their numbers even if publication fails.
        let Ok(previous) = prerelease_version(identifier) else {
            continue;
        };
        if previous == version {
            return Err(format!("Release identifier {version} already has a tag"));
        }
        if latest.is_none_or(|latest| previous.cmp_numeric(&latest).is_gt()) {
            latest = Some(previous);
        }
    }

    let expected_minor = match latest {
        Some(previous) if version.year() < previous.year() => {
            return Err(format!(
                "Release year precedes the latest prerelease {previous}"
            ));
        }
        Some(previous) if version.year() == previous.year() => previous.minor() + 1,
        _ => 0,
    };
    if version.minor() != expected_minor {
        return Err(format!(
            "Expected minor counter {expected_minor} for the {} prerelease sequence",
            version.year()
        ));
    }
    Ok(())
}

fn require_clean_revision(root: &Path, revision: &str) -> Result<(), String> {
    let changes = git_output(root, &["status", "--porcelain=v1", "--untracked-files=all"])?;
    if !changes.is_empty() {
        return Err("Release requires a clean worktree".into());
    }

    let current = git_output(root, &["rev-parse", "--verify", "HEAD"])?;
    if current.trim() != revision {
        return Err("Release HEAD changed during validation".into());
    }
    Ok(())
}

fn git_output(root: &Path, args: &[&str]) -> Result<String, String> {
    let command = format!("git {}", args.join(" "));
    let output = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .map_err(|error| format!("{command} failed to start: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "{command} failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    String::from_utf8(output.stdout).map_err(|_| format!("{command} returned non-UTF-8 output"))
}

#[cfg(test)]
mod tests;
