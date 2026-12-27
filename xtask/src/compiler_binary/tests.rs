//! Cargo artifact selection and symbol lookup for benchmark compiler builds.

use super::*;
use serde_json::json;
use std::fs;

#[test]
fn selects_the_fresh_moth_binary_among_other_build_messages() {
    let target = tempfile::tempdir().unwrap();
    let release = target.path().join("custom output/release");
    fs::create_dir_all(&release).unwrap();
    let binary = release.join("moth");
    fs::write(&binary, []).unwrap();

    let messages = format!(
        r#"build tool output
{{"stage":"rustc"}}
{{"reason":"compiler-artifact","target":{{"name":"moth","kind":["lib"]}},"executable":null}}
{{"reason":"compiler-artifact","target":{{"name":"other","kind":["bin"]}},"executable":"other"}}
{{"reason":"compiler-artifact","target":{{"name":"moth","kind":["bin"]}},"executable":{},"fresh":true}}
{{"reason":"compiler-artifact","target":{{"name":"moth","kind":["example"]}},"executable":"example"}}
{{"reason":"build-finished","success":true}}"#,
        json!(binary)
    );

    assert_eq!(compiler_executable(messages.as_bytes()).unwrap(), binary);
}

#[test]
fn profiling_symbol_search_follows_the_target_and_executable_suffix() {
    let target = tempfile::tempdir().unwrap();
    let profile = target
        .path()
        .join("configured/x86_64-pc-windows-msvc/profiling");
    let binary = profile.join("moth.exe");
    let bundle = profile.join("moth.exe.dSYM");
    let dwarf = bundle.join("Contents/Resources/DWARF");
    fs::create_dir_all(&dwarf).unwrap();
    fs::write(&binary, []).unwrap();

    let artifact = json!({
        "reason": "compiler-artifact",
        "target": {"name": "moth", "kind": ["bin"]},
        "filenames": [profile.join("moth.pdb"), binary],
        "executable": binary,
    });
    let path = compiler_executable(artifact.to_string().as_bytes()).unwrap();
    assert_eq!(path, binary);
    assert_eq!(
        candidate_symbol_dirs_for_binary(&path, &path.with_added_extension("dSYM")),
        [profile, bundle, dwarf]
    );
}

#[test]
fn missing_executable_record_never_falls_back_to_filenames() {
    let target = tempfile::tempdir().unwrap();
    let stale = target.path().join("moth");
    fs::write(&stale, []).unwrap();
    let artifact = json!({
        "reason": "compiler-artifact",
        "target": {"name": "moth", "kind": ["bin"]},
        "filenames": [stale],
        "executable": null,
    });
    let error = compiler_executable(artifact.to_string().as_bytes()).unwrap_err();
    assert!(error.contains("did not report an executable"), "{error}");
}

#[test]
fn refuses_to_guess_between_multiple_build_targets() {
    let messages = br#"{"reason":"compiler-artifact","target":{"name":"moth","kind":["bin"]},"executable":"one/release/moth"}
{"reason":"compiler-artifact","target":{"name":"moth","kind":["bin"]},"executable":"two/release/moth"}"#;
    let error = compiler_executable(messages).unwrap_err();
    assert!(error.contains("multiple moth executables"), "{error}");
}

#[test]
fn parse_dwarfdump_uuids_extracts_uppercase_uuid_values() {
    let output = "\
UUID: abcdefab-1234-5678-90ab-abcdefabcdef (arm64) target/profiling/moth
UUID: 11111111-2222-3333-4444-555555555555 (x86_64) target/profiling/moth
";

    assert_eq!(
        parse_dwarfdump_uuids(output),
        vec![
            "ABCDEFAB-1234-5678-90AB-ABCDEFABCDEF".to_string(),
            "11111111-2222-3333-4444-555555555555".to_string()
        ]
    );
}

#[test]
fn dsym_uuid_match_display_labels_are_stable() {
    assert_eq!(DsymUuidMatch::Yes.as_str(), "yes");
    assert_eq!(DsymUuidMatch::No.as_str(), "no");
    assert_eq!(DsymUuidMatch::Unknown.as_str(), "unknown");
}
