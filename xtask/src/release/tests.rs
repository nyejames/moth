//! Release-policy checks around the official ObVer parser.

use super::*;

#[test]
fn repository_pin_is_canonical_and_matches_the_compiler() {
    let root = workspace_root().expect("workspace root should exist");
    let version = pinned_version(&root).expect("repository VERSION should be valid");
    assert_eq!(version.to_string(), moth::RELEASE_VERSION);
}

#[test]
fn pin_requires_exact_canonical_file_and_embedded_identity() {
    let version = check_version_file("2026.0-alpha", "2026.0-alpha\n")
        .expect("canonical pin should be accepted");
    assert_eq!(version.label(), Some("alpha"));

    for contents in [
        "2026.0-alpha",
        "2026.0-alpha\n\n",
        " 2026.0-alpha\n",
        "2026.0-alpha \n",
        "2026.0.0-alpha\n",
        "2026.1-alpha\n",
    ] {
        assert!(
            check_version_file("2026.0-alpha", contents).is_err(),
            "{contents:?}"
        );
    }
}

#[test]
fn public_release_requires_canonical_obver_and_moth_prerelease_policy() {
    for valid in [
        "2026.0-alpha",
        "2026.1-beta",
        "2026.2-rc",
        "2026.999999-pre_release",
    ] {
        assert!(prerelease_version(valid).is_ok(), "{valid}");
    }
    for invalid in [
        "0000.0-alpha",
        "2026.1000000-alpha",
        "2026.01-alpha",
        "2026.0.0-alpha",
        "2026.0-Alpha",
        "2026.0-alpha__next",
        "2026-02-29.0-alpha",
        "2026-11.0-alpha",
        "2026.0.1-alpha",
        "2026.0-debug",
        "2026.0",
        "0.1.12",
    ] {
        assert!(prerelease_version(invalid).is_err(), "{invalid}");
    }
}

#[test]
fn release_tag_must_match_the_full_build_identifier() {
    let version = prerelease_version("2026.0-alpha").expect("valid prerelease");
    assert!(require_matching_tag(version, "v2026.0-alpha").is_ok());
    for wrong in [
        "2026.0-alpha",
        "v2026.0-beta",
        "v2026.0.0-alpha",
        "v2026.0",
        "v2026.1-alpha",
        "v0.1.12",
    ] {
        assert!(require_matching_tag(version, wrong).is_err(), "{wrong}");
    }
}

#[test]
fn prerelease_sequence_uses_numeric_order_and_resets_only_in_a_later_year() {
    let tags = [
        "v2026.9-alpha",
        "v2026.10-beta",
        "unrelated",
        "vbad",
        "v2026.10.0-alpha",
    ];
    for valid in ["2026.11-rc", "2027.0-alpha"] {
        let version = prerelease_version(valid).expect("valid identifier");
        assert!(
            check_history(version, tags.into_iter(), None).is_ok(),
            "{valid}"
        );
    }
    for invalid in [
        "2025.0-alpha",
        "2026.9-alpha",
        "2026.10-rc",
        "2026.12-alpha",
        "2027.1-alpha",
    ] {
        let version = prerelease_version(invalid).expect("valid identifier");
        assert!(
            check_history(version, tags.into_iter(), None).is_err(),
            "{invalid}"
        );
    }

    let first = prerelease_version("2026.0-alpha").expect("valid identifier");
    assert!(check_history(first, std::iter::empty(), None).is_ok());
    let skipped = prerelease_version("2026.1-alpha").expect("valid identifier");
    assert!(check_history(skipped, std::iter::empty(), None).is_err());
}

#[test]
fn tagged_ci_excludes_only_its_own_tag_from_history() {
    let version = prerelease_version("2026.1-beta").expect("valid identifier");
    let tags = ["v2026.0-alpha", "v2026.1-beta"];

    assert!(check_history(version, tags.into_iter(), None).is_err());
    assert!(check_history(version, tags.into_iter(), Some("v2026.1-beta")).is_ok());
    assert!(
        check_history(
            version,
            ["v2026.0-alpha", "v2026.1-beta", "v2026.1-alpha"].into_iter(),
            Some("v2026.1-beta")
        )
        .is_err()
    );
}

#[test]
fn release_requires_a_clean_unchanged_revision_and_tagged_head() {
    let directory = tempfile::tempdir().expect("temporary repository should exist");
    let root = directory.path();
    git_output(root, &["init"]).expect("git repository should initialise");
    git_output(root, &["config", "user.name", "Release test"]).expect("configure git name");
    git_output(root, &["config", "user.email", "test@example.com"]).expect("configure git email");
    git_output(root, &["config", "commit.gpgsign", "false"]).expect("disable commit signing");
    fs::write(root.join("VERSION"), format!("{}\n", moth::RELEASE_VERSION))
        .expect("write pinned version");
    git_output(root, &["add", "VERSION"]).expect("stage version");
    git_output(root, &["commit", "-m", "initial"]).expect("commit version");

    let revision =
        git_output(root, &["rev-parse", "--verify", "HEAD"]).expect("capture original revision");
    let revision = revision.trim();
    require_clean_revision(root, revision).expect("clean revision should pass");
    let tag = format!("v{}", moth::RELEASE_VERSION);
    git_output(root, &["tag", "--no-sign", &tag]).expect("tag original revision");

    fs::write(root.join("pending.txt"), "changed\n").expect("write untracked file");
    let dirty = require_clean_revision(root, revision).expect_err("untracked file must fail");
    assert!(dirty.contains("clean worktree"));
    git_output(root, &["add", "pending.txt"]).expect("stage change");
    assert!(require_clean_revision(root, revision).is_err());
    git_output(root, &["commit", "-m", "changed"]).expect("commit change");

    let moved = require_clean_revision(root, revision).expect_err("moved HEAD must fail");
    assert!(moved.contains("HEAD changed"));
    let mismatched = check_tagged_version(root, &tag).expect_err("tag points to old revision");
    assert!(mismatched.contains("does not identify the checked-out HEAD"));
}
