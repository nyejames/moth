//! A site with generated outputs across a sequence of edits in one output folder.
//!
//! WHY: the integration runner builds each case once. These tests prove that a rebuild leaves
//!      exactly what a first build of the same sources writes, and that a failed build leaves the
//!      last good site alone.

use super::run_build_command;
use crate::build_system::build::BuilderSelection;
use crate::compiler_frontend::Flag;
use crate::compiler_frontend::build_config::BuildConfigInputSet;
use crate::compiler_frontend::compiler_errors::{CompilationOutcome, CompilationResult};
use crate::compiler_frontend::compiler_messages::render::terse::format_terse_compilation_result;
use crate::projects::check::run_check_command;
use crate::projects::html_project::html_project_builder::HtmlProjectBuilder;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

type Files = BTreeMap<String, Vec<u8>>;

/// Sources under edit, with one output folder for all of their builds.
struct Site {
    root: tempfile::TempDir,
    sources: Files,
}

impl Site {
    fn new(sources: &[(&str, &str)]) -> Self {
        let mut site = Self {
            root: tempfile::tempdir().expect("site directory"),
            sources: Files::new(),
        };
        for (path, text) in sources {
            site.write(path, text);
        }
        site
    }

    fn write(&mut self, path: &str, text: &str) {
        write_file(self.root.path(), path, text.as_bytes());
        self.sources.insert(path.to_owned(), text.into());
    }

    fn edit(&mut self, path: &str, from: &str, to: &str) {
        let text = String::from_utf8(self.sources[path].clone()).expect("source text");
        assert!(text.contains(from), "{path} should contain {from:?}");
        self.write(path, &text.replace(from, to));
    }

    fn remove(&mut self, path: &str) {
        fs::remove_file(self.root.path().join(path)).expect("remove a source");
        self.sources.remove(path);
    }

    fn outputs(&self) -> Files {
        read_files(&self.root.path().join("_dev"))
    }

    /// Check and rebuild. The result has to match a first build of the same sources.
    #[track_caller]
    fn rebuild(&self) -> Files {
        let before = self.outputs();
        check(self.root.path()).expect("the site should pass its check");
        assert_same(&before, &self.outputs());
        build(self.root.path(), &[]).expect("the site should build");
        let outputs = self.outputs();
        assert_same(&outputs, &self.first_build(&[], "_dev"));
        outputs
    }

    fn first_build(&self, flags: &[Flag], output: &str) -> Files {
        let fresh = tempfile::tempdir().expect("fresh site directory");
        for (path, bytes) in &self.sources {
            write_file(fresh.path(), path, bytes);
        }
        build(fresh.path(), flags).expect("the same sources should build from nothing");
        read_files(&fresh.path().join(output))
    }

    /// Check and build both report every one of `parts`, and the last good site stays.
    #[track_caller]
    fn expect_failure(&self, parts: &[&str]) {
        let before = self.outputs();
        for report in [check(self.root.path()), build(self.root.path(), &[])] {
            let report = report.expect_err("the site should be rejected");
            for part in parts {
                assert!(report.contains(part), "expected {part:?} in:\n{report}");
            }
        }
        assert_same(&before, &self.outputs());
    }
}

fn write_file(root: &Path, path: &str, bytes: &[u8]) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().expect("file parent")).expect("file directory");
    fs::write(path, bytes).expect("write a file");
}

/// Every file below `root`, including the manifest, by its path with forward slashes.
fn read_files(root: &Path) -> Files {
    fn visit(root: &Path, prefix: &str, files: &mut Files) {
        let Ok(entries) = fs::read_dir(root) else {
            return;
        };
        for entry in entries {
            let entry = entry.expect("output entry");
            let name = entry.file_name().into_string().expect("output name");
            let path = format!("{prefix}{name}");
            if entry.path().is_dir() {
                visit(&entry.path(), &format!("{path}/"), files);
            } else {
                files.insert(path, fs::read(entry.path()).expect("output bytes"));
            }
        }
    }
    let mut files = Files::new();
    visit(root, "", &mut files);
    files
}

/// Compare whole trees by bytes and name the differences, because the trees hold whole pages.
#[track_caller]
fn assert_same(left: &Files, right: &Files) {
    assert_eq!(changed(left, right), Vec::<&str>::new());
}

/// Every path which exists on one side only or holds other bytes.
fn changed<'a>(left: &'a Files, right: &'a Files) -> Vec<&'a str> {
    let mut paths: Vec<_> = left
        .iter()
        .filter(|(path, bytes)| right.get(*path) != Some(bytes))
        .chain(right.iter().filter(|(path, _)| !left.contains_key(*path)))
        .map(|(path, _)| path.as_str())
        .collect();
    paths.sort_unstable();
    paths
}

#[track_caller]
fn text<'a>(files: &'a Files, path: &str) -> &'a str {
    let bytes = files
        .get(path)
        .unwrap_or_else(|| panic!("{path} should exist beside {:?}", files.keys()));
    std::str::from_utf8(bytes).expect("output text")
}

fn builder() -> BuilderSelection {
    BuilderSelection::new(HtmlProjectBuilder::new())
}

fn result_of(messages: CompilationResult<()>) -> Result<(), String> {
    match messages {
        Ok(CompilationOutcome::Success { .. }) => Ok(()),
        failure => Err(format_terse_compilation_result(&failure).join("\n")),
    }
}

fn build(root: &Path, flags: &[Flag]) -> Result<(), String> {
    let mut result = None;
    run_build_command(
        &builder(),
        root.to_str().expect("UTF-8 path"),
        flags,
        &BuildConfigInputSet::new(),
        root,
        |report| {
            result = Some(result_of(report.outcome.map(|outcome| match outcome {
                CompilationOutcome::Success { warnings, .. } => CompilationOutcome::Success {
                    value: (),
                    warnings,
                },
                CompilationOutcome::Diagnosed(reports) => CompilationOutcome::Diagnosed(reports),
            })));
        },
    );
    result.expect("the build should present its report")
}

fn check(root: &Path) -> Result<(), String> {
    let mut result = None;
    run_check_command(
        root.to_str().expect("UTF-8 path"),
        &BuildConfigInputSet::new(),
        &builder(),
        |report| result = Some(result_of(report.messages)),
    );
    result.expect("the check should present its report")
}

const ENTRY: &str = "blog/@entry.moth";
const HELLO_PAGE: &str = "blog/hello/index.html";
const HELLO: &str = "blog/posts/hello.mtf";

fn blog() -> Site {
    Site::new(&[
        ("@config.moth", "[in project_name:blog]\n"),
        (
            ENTRY,
            "@builder/web/site Route\n\n\
             posts #= @posts/*.mtf::File(Content)\n\n\
             [:<h1>Blog</h1>]\n\
             [loop posts |post|: <a href=\"[@::(post.metadata.stem)]\">[post.metadata.stem]</a>]\n\n\
             [in routes, loop posts |post|:\n    \
                 [if post.content is |article|:\n        \
                     [Route::Page(path = post.metadata.stem, title = post.metadata.stem, body = article)]\n    ]\n]\n\
             [in routes: [Route::File(path = \"feed.xml\", content = [:<feed logo='[@feed.svg]'/>])]]\n",
        ),
        ("blog/feed.svg", "<svg/>"),
        ("blog/posts/photo.svg", "<svg id='photo'/>"),
    ])
}

#[test]
fn posts_come_and_go_without_leaving_outputs_behind() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let mut site = blog();
    let empty = site.rebuild();
    assert!(text(&empty, "blog/index.html").contains("<h1>Blog</h1>"));
    assert_eq!(text(&empty, "blog/feed.xml"), "<feed logo='./feed.svg'/>");
    assert!(!text(&empty, ".moth_manifest").contains("posts"));

    site.write(HELLO, "# Hello\n");
    site.write(
        "blog/posts/second.mtf",
        "# Second\n\nAfter @::hello (Hello).\n",
    );
    let two = site.rebuild();
    assert!(text(&two, "blog/index.html").contains("href=\"/blog/second/\">second</a>"));
    assert!(text(&two, HELLO_PAGE).contains("<h1>Hello</h1>"));

    site.edit(HELLO, "# Hello", "# Hello again");
    let edited = site.rebuild();
    assert!(text(&edited, HELLO_PAGE).contains("<h1>Hello again</h1>"));
    assert_eq!(changed(&two, &edited), [HELLO_PAGE]);

    // A rename keeps the index right through the collection, but not a link spelled by hand.
    site.remove(HELLO);
    site.write("blog/posts/welcome.mtf", "# Hello again\n");
    site.expect_failure(&["MOTH-RULE-0095", "blog/posts/second.mtf|3:"]);
    site.edit("blog/posts/second.mtf", "@::hello", "@::welcome");
    let renamed = site.rebuild();
    assert!(renamed.contains_key("blog/welcome/index.html"));
    assert!(!renamed.contains_key(HELLO_PAGE));

    site.remove("blog/posts/second.mtf");
    site.remove("blog/posts/welcome.mtf");
    assert_same(&site.rebuild(), &empty);
}

/// Every profile and backend publishes the acceptance blog as exactly these files.
#[test]
fn the_static_blog_publishes_only_its_pages_feed_and_live_image() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let sources =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cases/html_generated_static_blog/input");
    let mut site = Site::new(&[]);
    for (path, bytes) in read_files(&sources) {
        site.write(&path, std::str::from_utf8(&bytes).expect("source text"));
    }
    let common = [
        ".moth_manifest",
        "blog/feed.xml",
        "blog/hello-world/index.html",
        "blog/index.html",
        "blog/posts/photo.svg",
        "blog/second/index.html",
        "index.html",
        "notes/2024/index.html",
        "notes/2025/index.html",
        "notes/index.html",
    ];
    let companions = ["", "blog/", "notes/"]
        .map(|entry| [format!("{entry}page.js"), format!("{entry}page.wasm")])
        .concat();
    for (flags, folder, extra) in [
        (vec![], "_dev", &[][..]),
        (vec![Flag::Release], "_release", &[][..]),
        (vec![Flag::HtmlWasm], "_dev", &companions[..]),
        (
            vec![Flag::Release, Flag::HtmlWasm],
            "_release",
            &companions[..],
        ),
    ] {
        let outputs = site.first_build(&flags, folder);
        let mut expected: Vec<&str> = common
            .into_iter()
            .chain(extra.iter().map(String::as_str))
            .collect();
        expected.sort_unstable();
        assert_eq!(outputs.keys().collect::<Vec<_>>(), expected);
        assert_eq!(outputs["blog/feed.xml"], b"<feed/>");
        assert_eq!(
            outputs["blog/posts/photo.svg"],
            site.sources["blog/posts/photo.svg"]
        );
        let children = common.iter().filter(|path| path.matches('/').count() == 2);
        for child in children.filter(|path| path.ends_with(".html")) {
            assert!(!text(&outputs, child).contains("<script"), "{child}");
        }
    }
}

#[test]
fn a_broken_last_post_publishes_no_part_of_the_site() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let mut site = blog();
    site.write(HELLO, "# Hello\n");
    site.write("blog/posts/z-last.mtf", "# Last\n");
    let good = site.rebuild();

    site.edit(HELLO, "# Hello", "# Unpublished");
    site.write("blog/posts/z-last.mtf", "# Last\n\n[missing_name]\n");
    site.expect_failure(&["z-last.mtf", "missing_name"]);

    // The post needs the collection which needs the post.
    site.write(
        "blog/listing.moth",
        "posts #= @posts/*.mtf::Content\n\ncount #= [loop posts |post|: [post]]\n",
    );
    site.write("blog/posts/z-last.mtf", "# Last\n\n[@listing count]\n");
    site.expect_failure(&["MOTH-RULE-0033", "blog/listing.moth"]);

    site.write("blog/posts/z-last.mtf", "# Last\n");
    site.remove("blog/listing.moth");
    let repaired = site.rebuild();
    assert!(text(&repaired, HELLO_PAGE).contains("<h1>Unpublished</h1>"));
    assert_eq!(
        repaired.keys().collect::<Vec<_>>(),
        good.keys().collect::<Vec<_>>()
    );
}

#[test]
fn a_live_url_alone_decides_what_is_published() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let mut site = blog();
    let original = "blog/posts/hello.mtf";
    let photo = "blog/posts/photo.svg";
    site.write(
        HELLO,
        "# Hello\n\n[$html:<img src=\"[@posts/photo.svg]\">]\n",
    );
    let read = site.rebuild();
    assert!(text(&read, HELLO_PAGE).contains("src=\"../posts/photo.svg\""));
    assert!(read.contains_key(photo) && !read.contains_key(original));

    site.edit(ENTRY, "File(Content)", "File(Content, Url)");
    assert_same(&site.rebuild(), &read);

    let download =
        "[loop posts |post|: [if post.url is |url|: <a href=\"[url]\" download>Source</a>]]\n";
    let entry = String::from_utf8(site.sources[ENTRY].clone()).expect("source text");
    site.write(ENTRY, &format!("{entry}{download}"));
    let downloads = site.rebuild();
    assert!(text(&downloads, "blog/index.html").contains("href=\"./posts/hello.mtf\" download"));
    assert_eq!(downloads.get(original), site.sources.get(HELLO));

    // Unmanaged neighbours stay beside the outputs which go.
    let notes = site.root.path().join("_dev/blog/posts/notes.txt");
    fs::write(&notes, "mine").expect("write a neighbour");
    site.write(ENTRY, &entry);
    site.write(HELLO, "# Hello\n");
    let feed = "[in routes: [Route::File(path = \"feed.xml\", content = [:<feed logo='[@feed.svg]'/>])]]\n";
    site.edit(ENTRY, feed, "");
    build(site.root.path(), &[]).expect("the smaller site should build");
    let mut dropped = site.outputs();
    assert_eq!(
        dropped.remove("blog/posts/notes.txt").as_deref(),
        Some(&b"mine"[..])
    );
    assert_same(&dropped, &site.first_build(&[], "_dev"));
    for gone in [original, photo, "blog/feed.xml", "blog/feed.svg"] {
        assert!(!dropped.contains_key(gone), "{gone} should be gone");
    }
}

#[test]
fn bytes_reach_a_page_only_through_an_explicit_read() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let mut site = blog();
    site.write("blog/quote.txt", "first");
    site.write("blog/logo.svg", "<svg>1</svg>");
    let entry = String::from_utf8(site.sources[ENTRY].clone()).expect("source text");
    site.write(
        ENTRY,
        &format!("{entry}[:<img src=\"[@logo.svg]\"><q>[@quote.txt::Utf8]</q>]\n"),
    );
    let first = site.rebuild();
    assert!(!first.contains_key("blog/quote.txt"));

    site.write("blog/logo.svg", "<svg>2</svg>");
    let new_logo = site.rebuild();
    assert_eq!(text(&new_logo, "blog/logo.svg"), "<svg>2</svg>");
    assert_eq!(new_logo["blog/index.html"], first["blog/index.html"]);

    site.write("blog/quote.txt", "second");
    let new_quote = site.rebuild();
    assert!(text(&new_quote, "blog/index.html").contains("<q>second</q>"));

    // A check needs the bytes of the quote, but never those behind the URL.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let lock = |path: &str| {
            let path = site.root.path().join(path);
            fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).expect("lock a file");
            fs::read(&path).is_err()
        };
        if lock("blog/logo.svg") {
            check(site.root.path()).expect("a URL alone reads nothing");
            lock("blog/quote.txt");
            check(site.root.path()).expect_err("the explicit read should fail");
        }
    }
}

#[test]
fn a_repaired_conflict_and_new_addresses_replan_the_whole_site() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let mut site = blog();
    site.write(
        HELLO,
        "# Hello\n\n[$html:<img src=\"[@posts/photo.svg]\">]\n",
    );
    let default = site.rebuild();

    site.write("blog/hello/@entry.moth", "[:authored]\n");
    site.expect_failure(&["MOTH-CONFIG-0001", "hello"]);
    site.remove("blog/hello/@entry.moth");
    assert_same(&site.rebuild(), &default);

    site.write(
        "@config.moth",
        "[in project_name:blog]\n[in origin:/site]\n[in page_url_style:no_trailing_slash]\n",
    );
    let moved = site.rebuild();
    assert!(text(&moved, "blog/index.html").contains("href=\"/site/blog/hello\">hello</a>"));
    assert!(text(&moved, HELLO_PAGE).contains("src=\"./posts/photo.svg\""));
    assert_eq!(text(&moved, "blog/feed.xml"), "<feed logo='./feed.svg'/>");
    assert_eq!(
        moved.keys().collect::<Vec<_>>(),
        default.keys().collect::<Vec<_>>()
    );
}

#[test]
fn case_only_directory_renames_update_output_spelling_and_preserve_unmanaged_files() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let mut site = blog();
    site.write(
        "@entry.moth",
        "[:<h1>Home</h1><a href=\"/notes/\">Notes</a>]\n",
    );
    site.write("blog/posts/fourth.mtf", "# Fourth\n");
    site.write("notes/@entry.moth", "[:<h1>Notes</h1>]\n");

    let initial = site.rebuild();
    assert!(initial.contains_key("blog/fourth/index.html"));
    assert!(initial.contains_key("notes/index.html"));
    assert!(text(&initial, "blog/index.html").contains("href=\"/blog/fourth/\""));

    let output_root = site.root.path().join("_dev");
    let case_insensitive = output_root.join("blog/Fourth").exists();
    fs::write(output_root.join("blog/fourth/keep.txt"), b"keep-post")
        .expect("write unmanaged file in generated route directory");
    fs::write(output_root.join("notes/keep.txt"), b"keep-note")
        .expect("write unmanaged file in authored directory");

    // Two-step rename so case-insensitive filesystems always commit the new spelling.
    let mut rename_source = |from: &str, tmp: &str, to: &str| {
        let from_path = site.root.path().join(from);
        let tmp_path = site.root.path().join(tmp);
        let to_path = site.root.path().join(to);
        fs::rename(&from_path, &tmp_path).expect("move source to temp spelling");
        fs::rename(&tmp_path, &to_path).expect("move source to target spelling");
        let bytes = site.sources.remove(from).expect("tracked source entry");
        site.sources.insert(to.to_owned(), bytes);
    };
    rename_source(
        "blog/posts/fourth.mtf",
        "blog/posts/fourth.tmp",
        "blog/posts/Fourth.mtf",
    );
    fs::rename(
        site.root.path().join("notes"),
        site.root.path().join("notes.tmp"),
    )
    .expect("move notes directory to temp spelling");
    fs::rename(
        site.root.path().join("notes.tmp"),
        site.root.path().join("Notes"),
    )
    .expect("move notes directory to target spelling");
    let note_bytes = site
        .sources
        .remove("notes/@entry.moth")
        .expect("tracked note entry");
    site.sources
        .insert("Notes/@entry.moth".to_owned(), note_bytes);

    build(site.root.path(), &[]).expect("incremental rebuild after case-only renames");
    let mut after = site.outputs();
    let served = crate::projects::dev_server::capture_served_artifacts(&output_root)
        .expect("capture served artifacts");

    assert!(text(&after, "blog/index.html").contains("href=\"/blog/Fourth/\""));
    assert!(after.contains_key("blog/Fourth/index.html"));
    assert!(!after.contains_key("blog/fourth/index.html"));
    assert!(after.contains_key("Notes/index.html"));
    assert!(!after.contains_key("notes/index.html"));
    assert!(served.contains_key(Path::new("blog/Fourth/index.html")));
    assert!(!served.contains_key(Path::new("blog/fourth/index.html")));
    assert!(served.contains_key(Path::new("Notes/index.html")));
    assert!(!served.contains_key(Path::new("notes/index.html")));

    let manifest = text(&after, ".moth_manifest");
    assert!(manifest.contains("blog/Fourth/index.html"));
    assert!(!manifest.contains("blog/fourth/index.html"));
    assert!(manifest.contains("Notes/index.html"));
    assert!(!manifest.contains("notes/index.html"));

    let (post_keep, note_keep) = if case_insensitive {
        ("blog/Fourth/keep.txt", "Notes/keep.txt")
    } else {
        ("blog/fourth/keep.txt", "notes/keep.txt")
    };
    assert_eq!(after.remove(post_keep).as_deref(), Some(&b"keep-post"[..]));
    assert_eq!(after.remove(note_keep).as_deref(), Some(&b"keep-note"[..]));
    assert_same(&after, &site.first_build(&[], "_dev"));

    // A normal rebuild with the already-correct case keeps outputs and unmanaged files identical.
    build(site.root.path(), &[]).expect("unchanged rebuild after case-only renames");
    let mut unchanged = site.outputs();
    assert_eq!(
        unchanged.remove(post_keep).as_deref(),
        Some(&b"keep-post"[..])
    );
    assert_eq!(
        unchanged.remove(note_keep).as_deref(),
        Some(&b"keep-note"[..])
    );
    assert_same(&unchanged, &after);
}
