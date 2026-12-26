use super::{
    ClassifiedSource, SourceClassification, SourceFileKind, SourceLogicalIdentity, SourceOwnership,
    SourceTreeIndex, SyntheticBoundaries, UnrootedSourceLogicalPath, collect_template_paths,
    validate_unique_source_logical_identities,
};
use crate::builder_surface::external_import_providers::registry::ExternalImportProviderRegistry;
use crate::builder_surface::{SourceFileKindRegistry, SourcePackageRegistry};
use crate::compiler_frontend::compiler_errors::InfrastructureFailureKind;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::projects::settings::Config;
use std::fs;
use std::path::PathBuf;

#[test]
fn resource_root_synthetic_walk_reuses_indexed_cuts_and_probes_only_unknown_directories() {
    for bounded_entry in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let entry_file = root.join("@entry.moth");
        let ordinary = root.join("ordinary");
        let raw = ordinary.join("raw");
        let restored = raw.join("restored");
        fs::create_dir_all(&restored).unwrap();
        fs::write(&entry_file, "").unwrap();
        fs::write(raw.join("@resources.moth"), "").unwrap();
        fs::write(restored.join("@mod.moth"), "").unwrap();
        let document = restored.join("page.mtf");
        fs::write(&document, "").unwrap();
        #[cfg(unix)]
        let config_loop = {
            let directory = root.join("config-loop");
            fs::create_dir(&directory).unwrap();
            std::os::unix::fs::symlink("@config.moth", directory.join("@config.moth")).unwrap();
            directory
        };

        let mut strings = StringTable::new();
        let linked_targets = if bounded_entry {
            SourceTreeIndex::bounded_single_file_index(
                &entry_file,
                &Config::new(root.clone()),
                &SourcePackageRegistry::default(),
                &SourceFileKindRegistry::default(),
                &ExternalImportProviderRegistry::default(),
                &mut strings,
            )
            .unwrap()
            .unwrap()
            .into_linked_targets()
        } else {
            let (documents, targets) = collect_template_paths(&root, true, &mut strings).unwrap();
            assert_eq!(documents, [document]);
            targets
        };
        let mut boundaries = SyntheticBoundaries::default();
        boundaries.linked_targets = linked_targets;

        // Change marker spellings after indexing so a repeated probe would reverse each verdict.
        fs::write(ordinary.join("@resources.moth"), "").unwrap();
        fs::remove_file(raw.join("@resources.moth")).unwrap();
        fs::remove_file(restored.join("@mod.moth")).unwrap();
        assert!(!boundaries.escapes_module(&ordinary, &root).unwrap());
        assert!(
            boundaries
                .is_raw_source(&raw.join("sample.moth"), &root)
                .unwrap()
        );
        assert!(
            !boundaries
                .is_raw_source(&restored.join("sample.moth"), &root)
                .unwrap()
        );
        assert!(!boundaries.escapes_module(&restored, &restored).unwrap());

        let unindexed = restored.join("late");
        fs::create_dir(&unindexed).unwrap();
        fs::write(unindexed.join("@resources.moth"), "").unwrap();
        assert!(
            boundaries
                .is_raw_source(&unindexed.join("sample.moth"), &restored)
                .unwrap()
        );

        #[cfg(unix)]
        {
            let failure = boundaries.escapes_module(&config_loop, &root).unwrap_err();
            assert_eq!(failure.kind, InfrastructureFailureKind::Filesystem);

            let alias = root.join("alias");
            std::os::unix::fs::symlink(&raw, &alias).unwrap();
            assert!(
                boundaries
                    .is_raw_source(&alias.join("sample.moth"), &root)
                    .unwrap()
            );
        }
    }
}

#[test]
fn duplicate_logical_identity_is_rejected_with_identity_and_physical_paths() {
    let classified_source = |canonical_path: &str| ClassifiedSource {
        canonical_path: PathBuf::from(canonical_path),
        classification: SourceClassification::CompilerSemantic(SourceFileKind::Moth),
        logical_identity: SourceLogicalIdentity::Unrooted(
            UnrootedSourceLogicalPath::from_portable("duplicate.moth".to_owned()),
        ),
        ownership: SourceOwnership::Unrooted,
    };
    let classified = vec![
        classified_source("/first/duplicate.moth"),
        classified_source("/second/duplicate.moth"),
    ];

    let error = validate_unique_source_logical_identities(&classified)
        .expect_err("duplicate logical identities must be rejected");
    assert_eq!(error.kind, InfrastructureFailureKind::Internal);
    assert!(error.message.contains("/first/duplicate.moth"));
    assert!(error.message.contains("/second/duplicate.moth"));
}
