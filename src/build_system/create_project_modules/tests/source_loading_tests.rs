use super::*;

use std::fs;

#[test]
fn selected_source_text_map_reads_selected_once_and_leaves_other_slots_pending() {
    let _test_guard = crate::timing::lock_instrumentation_tests();
    let temp_root = tempfile::tempdir().expect("source-loading test root should exist");
    let selected_path = temp_root.path().join("selected.moth");
    let provider_path = temp_root.path().join("provider-owned.js");
    fs::write(&selected_path, "selected").expect("selected source should be writable");
    fs::write(&provider_path, "provider").expect("provider source should be writable");
    let selected_path =
        fs::canonicalize(selected_path).expect("selected source should canonicalize");
    let provider_path =
        fs::canonicalize(provider_path).expect("provider source should canonicalize");

    let tracked_root =
        fs::canonicalize(temp_root.path()).expect("source-loading test root should canonicalize");
    super::super::source_loading_test_support::reset_source_read_count_for_test(&tracked_root);
    let mut selected = SelectedSourceTextMap::default();
    assert_eq!(
        selected
            .load(&selected_path)
            .expect("selected source should load")
            .as_ref(),
        "selected"
    );
    assert_eq!(
        selected
            .load(&selected_path)
            .expect("selected source should be cached")
            .as_ref(),
        "selected"
    );

    assert_eq!(
        super::super::source_loading_test_support::source_read_count_for_path_for_test(
            &selected_path
        ),
        1
    );
    assert_eq!(
        super::super::source_loading_test_support::source_read_count_for_path_for_test(
            &provider_path
        ),
        0
    );
    assert_eq!(selected.entries.len(), 1);
    assert!(selected.entries.contains_key(&selected_path));
}

#[test]
fn damaged_set_explanation_rewrites_only_registered_filesystem_reads() {
    let damaged = DamagedSourceSet {
        package_prefix: String::from("core/html"),
        report: String::from("The compiler-shipped package set is incomplete."),
    };
    let classified = |io_kind: std::io::ErrorKind,
                      damaged_source_set: Option<&DamagedSourceSet>| {
        classify_selected_source_read(
            Path::new("/missing-source"),
            std::io::Error::new(io_kind, "read failed"),
            damaged_source_set,
        )
    };

    let SourceReadError::Infrastructure(failure) =
        classified(std::io::ErrorKind::PermissionDenied, Some(&damaged))
    else {
        panic!("a filesystem read failure must stay an infrastructure failure");
    };
    assert!(
        failure.message.contains("@core/html")
            && failure.message.contains("incomplete")
            && failure.message.contains("read failed"),
        "the shipped read failure keeps its OS cause and names the damaged set: {}",
        failure.message
    );

    let SourceReadError::Infrastructure(failure) =
        classified(std::io::ErrorKind::Other, Some(&damaged))
    else {
        panic!("a transient read failure must stay an infrastructure failure");
    };
    assert!(
        !failure.message.contains("@core/html"),
        "descriptor exhaustion and other transient I/O stay ordinary: {}",
        failure.message
    );

    let SourceReadError::Infrastructure(failure) =
        classified(std::io::ErrorKind::PermissionDenied, None)
    else {
        panic!("a filesystem read failure must stay an infrastructure failure");
    };
    assert!(
        !failure.message.contains("@core/html"),
        "ordinary boundaries keep their operational error unchanged: {}",
        failure.message
    );

    let SourceReadError::Infrastructure(failure) =
        classified(std::io::ErrorKind::InvalidData, Some(&damaged))
    else {
        panic!("undecodable shipped source text is installation damage");
    };
    assert!(
        failure.message.contains("@core/html") && failure.message.contains("incomplete"),
        "invalid UTF-8 in a shipped source names the damaged set: {}",
        failure.message
    );
    assert!(matches!(
        classified(std::io::ErrorKind::InvalidData, None),
        SourceReadError::NonUtf8
    ));
}

#[test]
fn selected_source_text_map_caches_invalid_utf8_as_a_terminal_non_utf8_outcome() {
    let _test_guard = crate::timing::lock_instrumentation_tests();
    let temp_root = tempfile::tempdir().expect("source-loading test root should exist");
    let invalid_path = temp_root.path().join("invalid.moth");
    fs::write(&invalid_path, [0xff_u8, 0xfe, b'x']).expect("invalid source should be writable");
    let invalid_path = fs::canonicalize(invalid_path).expect("invalid source should canonicalize");

    let tracked_root =
        fs::canonicalize(temp_root.path()).expect("source-loading test root should canonicalize");
    super::super::source_loading_test_support::reset_source_read_count_for_test(&tracked_root);
    let mut selected = SelectedSourceTextMap::default();
    assert!(matches!(
        selected.load(&invalid_path),
        Err(SourceReadError::NonUtf8)
    ));
    assert!(matches!(
        selected.load(&invalid_path),
        Err(SourceReadError::NonUtf8)
    ));

    assert_eq!(
        super::super::source_loading_test_support::source_read_count_for_path_for_test(
            &invalid_path
        ),
        1
    );
    assert!(!selected.contains_successful(&invalid_path));

    // The same bytes in a compiler-shipped boundary are installation damage, not an
    // authored decoding diagnostic.
    let mut shipped = SelectedSourceTextMap::for_package_boundary(
        PackageSetMembership::CompilerShipped,
        "core/html",
    );
    let Err(SourceReadError::Infrastructure(failure)) = shipped.load(&invalid_path) else {
        panic!("invalid UTF-8 in a shipped source must be an infrastructure failure");
    };
    assert!(
        failure.message.contains("@core/html") && failure.message.contains("incomplete"),
        "the shipped decoding failure names the damaged set: {}",
        failure.message
    );
}
