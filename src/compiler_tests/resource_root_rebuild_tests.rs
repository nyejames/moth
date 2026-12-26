//! Compare published resource-root edits with a fresh build of the same inputs.
//! The case runner owns the page contract; here we can also see deferred copies,
//! semantic reads, and files left by earlier successful generations.

use crate::build_system::build::{
    BuildResult, BuilderSelection, PublishedBuildOutput, build_project, publish_build_outputs,
};
use crate::build_system::create_project_modules::resource_inputs::ResourceContentState;
use crate::build_system::output::OutputPlan;
use crate::compiler_frontend::Flag;
use crate::compiler_frontend::build_config::BuildConfigInputSet;
use crate::compiler_frontend::compiler_errors::CompilationOutcome;
use crate::compiler_frontend::compiler_messages::DiagnosticDiscoveryStops;
use crate::compiler_tests::test_fs::{assert_path_missing, directory_files};
use crate::projects::check::run_check_command;
use crate::projects::html_project::html_project_builder::HtmlProjectBuilder;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

fn build(root: &Path, flags: &[Flag]) -> BuildResult {
    let mut stops = DiagnosticDiscoveryStops::NONE;
    match build_project(
        &HtmlProjectBuilder::new(),
        root.to_str().unwrap(),
        flags,
        &BuildConfigInputSet::new(),
        &mut stops,
    )
    .unwrap_or_else(|never| match never {})
    .unwrap()
    {
        CompilationOutcome::Success { value, .. } => value,
        CompilationOutcome::Diagnosed(reports) => panic!("unexpected site rejection: {reports:?}"),
    }
}

fn publish(build: BuildResult) -> PathBuf {
    match publish_build_outputs(build, |build| {
        Ok(OutputPlan::Directory(
            build.directory_output_plan.take().unwrap(),
        ))
    })
    .unwrap()
    {
        PublishedBuildOutput::Written { outputs, .. } => outputs.output_root,
        PublishedBuildOutput::Failed { reports, .. }
        | PublishedBuildOutput::FinalisationFailed { reports } => {
            panic!("publication failed: {reports:?}")
        }
    }
}

fn write_input(root: &Path, path: &str, bytes: &[u8]) {
    let file = root.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, bytes).unwrap();
}

fn assert_copies(build: &BuildResult, expected: &[&str]) {
    let mut paths: Vec<_> = build
        .project
        .deferred_resources
        .iter()
        .map(|copy| copy.relative_output_path.as_path())
        .collect();
    paths.sort();
    assert!(
        paths.iter().copied().eq(expected.iter().map(Path::new)),
        "actual {paths:?}, expected {expected:?}"
    );
}

fn artifacts(directory: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = directory_files(directory);
    files.remove(Path::new(
        crate::build_system::output::manifest::BUILD_MANIFEST_FILENAME,
    ));
    files
}

#[test]
fn resource_root_live_downloads_and_semantic_reads_follow_only_their_consumers() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cases/resource_root_shared_files/input");
    let mut files = BTreeMap::from([("@config.moth", b"[in project_name:site]\n".to_vec())]);
    write_input(&root, "@config.moth", &files["@config.moth"]);
    for path in [
        "@entry.moth",
        "blog/@entry.moth",
        "blog/posts/first.mtf",
        "examples/@resources.moth",
        "examples/picture.png",
        "examples/views/card.mtf",
        "examples/hello.moth",
    ] {
        let bytes = fs::read(fixture.join(path)).unwrap();
        write_input(&root, path, &bytes);
        files.insert(path, bytes);
    }
    let mut checked = false;
    run_check_command(
        root.to_str().unwrap(),
        &BuildConfigInputSet::new(),
        &BuilderSelection::new(HtmlProjectBuilder::new()),
        |report| {
            assert!(
                matches!(report.messages, Ok(CompilationOutcome::Success { .. })),
                "{:?}",
                report.messages
            );
            checked = true;
        },
    );
    assert!(checked);
    assert_path_missing(&root.join("_dev"));
    assert_path_missing(&root.join("_release"));

    let picture = "examples/picture.png";
    let sample = "examples/hello.moth";
    let first = build(&root, &[]);
    assert_copies(&first, &[picture]);
    let output = publish(first);
    let published = artifacts(&output);
    assert_eq!(published[Path::new(picture)], files[picture]);
    assert!(
        published.keys().map(PathBuf::as_path).eq([
            "blog/first/index.html",
            "blog/index.html",
            picture,
            "index.html"
        ]
        .map(Path::new)),
        "{:?}",
        published.keys()
    );
    let neighbor = output.join("neighbor.txt");
    fs::write(&neighbor, "unmanaged").unwrap();

    let mut rebuild = |edits: &[(&'static str, Option<&[u8]>)], copies: &[&str]| {
        for &(name, bytes) in edits {
            if let Some(bytes) = bytes {
                write_input(&root, name, bytes);
                files.insert(name, bytes.to_vec());
            } else {
                fs::remove_file(root.join(name)).unwrap();
                files.remove(name).unwrap();
            }
        }
        let edited = build(&root, &[]);
        assert_copies(&edited, copies);
        let inputs = &edited.project.resource_inputs;
        for name in ["examples/plain.dat", "examples/unused.svg", picture] {
            let path = root.join(name);
            if name == picture && !copies.contains(&picture) {
                continue;
            }
            let record = inputs
                .records()
                .iter()
                .find(|record| record.canonical_source_path() == path)
                .unwrap_or_else(|| panic!("missing selected input {name}"));
            assert_eq!(record.content(), ResourceContentState::Unhashed, "{name}");
            assert!(inputs.snapshot_for_path(&path).is_none(), "{name}");
        }
        for name in [sample, "examples/octet.bin"] {
            assert_eq!(
                inputs
                    .snapshot_for_path(&root.join(name))
                    .unwrap()
                    .as_bytes(),
                files[name]
            );
        }
        // A writer that tries to materialize either unused selection must fail here.
        let unused = ["examples/unused.svg", "examples/plain.dat"];
        for name in unused {
            fs::remove_file(root.join(name)).unwrap();
        }
        let mut result = artifacts(&publish(edited));
        for name in unused {
            write_input(&root, name, &files[name]);
        }
        assert_eq!(
            result.remove(Path::new("neighbor.txt")).unwrap(),
            b"unmanaged"
        );
        for name in copies {
            assert_eq!(result[Path::new(name)], files[name], "{name}");
        }
        let clean = tempfile::tempdir().unwrap();
        for (name, bytes) in files.iter().rev() {
            write_input(clean.path(), name, bytes);
        }
        assert_eq!(result, artifacts(&publish(build(clean.path(), &[]))));
        result
    };
    let home = r#"count #{values [Byte]  -> I32:
    return values.length()
}

meta #= @examples/plain.dat::File()
unused #= @examples/unused.svg::File(Url)
octets #= @examples/octet.bin::Bytes
links #= @examples/*.txt

[:[meta.metadata.path];[unused.metadata.path];bytes=[count(octets)]]
[loop links |url|: ([url])]
[$html:<a href="[@examples/hello.moth]">download</a>]
"#;
    let with_image = format!("{home}\n[$html:<img src=\"[@examples/picture.png]\">]\n");
    let shared = [sample, picture];
    let initial = rebuild(
        &[
            ("@entry.moth", Some(with_image.as_bytes())),
            ("examples/plain.dat", Some(b"metadata")),
            ("examples/unused.svg", Some(b"unused")),
            ("examples/octet.bin", Some(&[255])),
        ],
        &shared,
    );
    let index = Path::new("index.html");
    let html =
        |result: &BTreeMap<PathBuf, Vec<u8>>| String::from_utf8(result[index].clone()).unwrap();
    assert!(html(&initial).contains("plain.dat;unused.svg;bytes=1"));
    assert!(html(&initial).contains("href=\"./examples/hello.moth\""));
    let unchanged = rebuild(
        &[
            ("examples/plain.dat", Some(&[254])),
            ("examples/unused.svg", Some(b"changed")),
            ("examples/unrelated.bin", Some(b"unrelated")),
        ],
        &shared,
    );
    assert_eq!(initial, unchanged);
    let image = rebuild(&[(picture, Some(b"replacement"))], &shared);
    assert_eq!(image[index], initial[index]);
    let text = rebuild(
        &[
            (sample, Some(b"bad {")),
            ("examples/octet.bin", Some(&[255, 0, 1])),
        ],
        &shared,
    );
    assert!(html(&text).contains("bytes=3"));
    assert!(
        std::str::from_utf8(&text[Path::new("blog/index.html")])
            .unwrap()
            .contains("hello.moth: 5 characters")
    );
    let ordered = rebuild(
        &[
            ("examples/z.txt", Some(b"z")),
            ("examples/a.txt", Some(b"a")),
        ],
        &["examples/a.txt", sample, picture, "examples/z.txt"],
    );
    let page = html(&ordered);
    assert!(page.find("./examples/a.txt").unwrap() < page.find("./examples/z.txt").unwrap());
    let renamed = rebuild(
        &[("examples/a.txt", None), ("examples/b.txt", Some(b"a"))],
        &["examples/b.txt", sample, picture, "examples/z.txt"],
    );
    let page = html(&renamed);
    assert!(!page.contains("./examples/a.txt"));
    assert!(page.find("./examples/b.txt").unwrap() < page.find("./examples/z.txt").unwrap());
    let removed = rebuild(
        &[("examples/b.txt", None), ("examples/z.txt", None)],
        &shared,
    );
    assert_eq!(removed, text);
    rebuild(&[("@entry.moth", Some(home.as_bytes()))], &shared);
    rebuild(
        &[("blog/posts/first.mtf", Some(b"# No image\n"))],
        &[sample],
    );
    assert_path_missing(&output.join(picture));
}

#[test]
fn resource_root_paired_local_and_scoped_uses_share_one_copy_across_browser_bases() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for (name, source) in [
        (
            "@config.moth",
            "[in project_name:site]\n[in origin:/site]\n[in page_url_style:ignore]\n",
        ),
        ("@entry.moth", "[$html:<img src=\"[@blog/dot.svg]\">]\n"),
        ("blog/@resources.moth", ""),
        ("blog/dot.svg", "same"),
        (
            "blog/@entry.moth",
            "@builder/web/site Route\n[in favicon:[@dot.svg]]\n[:Blog]\n[in routes: [Route::File(path = \"site.css\", content = [:url([@dot.svg])])]]\n",
        ),
    ] {
        write_input(root, name, source.as_bytes());
    }
    for flags in [&[][..], &[Flag::Release, Flag::HtmlWasm][..]] {
        let site = build(root, flags);
        assert_copies(&site, &["blog/dot.svg"]);
        let output = publish(site);
        let read = |name| fs::read_to_string(output.join(name)).unwrap();
        assert_eq!(read("blog/dot.svg"), "same");
        assert!(read("index.html").contains("src=\"./blog/dot.svg\""));
        assert!(
            read("blog/index.html").contains("<link rel=\"icon\" href=\"/site/blog/dot.svg\">")
        );
        assert_eq!(read("blog/site.css"), "url(./dot.svg)");
    }
}
