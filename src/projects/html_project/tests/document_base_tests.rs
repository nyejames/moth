use super::{DocumentBase, relative_url};
use crate::compiler_frontend::compiler_errors::InfrastructureFailureKind;
use crate::projects::routing::{HtmlSiteConfig, PageUrlStyle};
use std::path::Path;

fn site(origin: &str, page_url_style: PageUrlStyle, redirect_index_html: bool) -> HtmlSiteConfig {
    HtmlSiteConfig {
        origin: origin.to_owned(),
        page_url_style,
        redirect_index_html,
    }
}

/// The URL which a browser requests for `reference` in the document at `address`.
fn resolve(address: &str, reference: &str) -> String {
    if reference.starts_with('/') {
        return reference.to_owned();
    }
    let mut segments: Vec<&str> = address.split('/').collect();
    segments.pop();
    for part in reference.split('/') {
        match part {
            "." => {}
            ".." => {
                assert!(
                    segments.len() > 1,
                    "{reference} climbs above the root of {address}"
                );
                segments.pop();
            }
            name => segments.push(name),
        }
    }
    segments.join("/")
}

/// Every address at which one policy serves `blog/hello/index.html`.
fn served_addresses(site: &HtmlSiteConfig) -> Vec<&'static str> {
    let mut addresses = match site.page_url_style {
        PageUrlStyle::TrailingSlash => vec!["/blog/hello/"],
        PageUrlStyle::NoTrailingSlash => vec!["/blog/hello"],
        PageUrlStyle::Ignore => vec!["/blog/hello/", "/blog/hello"],
    };
    if !site.redirect_index_html {
        addresses.push("/blog/hello/index.html");
    }
    addresses
}

#[test]
fn a_page_reaches_its_files_from_every_served_address() {
    use PageUrlStyle::{Ignore, NoTrailingSlash, TrailingSlash};
    let asset = Path::new("assets/a.svg");
    let companion = Path::new("blog/hello/page.js");
    for (style, redirect, expected) in [
        (TrailingSlash, true, "../../assets/a.svg"),
        (TrailingSlash, false, "../../assets/a.svg"),
        (NoTrailingSlash, true, "../assets/a.svg"),
        (NoTrailingSlash, false, "<origin>/assets/a.svg"),
        (Ignore, true, "<origin>/assets/a.svg"),
        (Ignore, false, "<origin>/assets/a.svg"),
    ] {
        for (origin, prefix) in [("/", ""), ("/site", "/site")] {
            let site = site(origin, style, redirect);
            let base = DocumentBase::of_page(Path::new("blog/hello/index.html"), &site);
            let asset_url = base.url_to(asset).unwrap();
            assert_eq!(asset_url, expected.replace("<origin>", prefix), "{site:?}");
            let companion_url = base.url_to(companion).unwrap();
            for address in served_addresses(&site) {
                let address = format!("{prefix}{address}");
                assert_eq!(
                    resolve(&address, &asset_url),
                    format!("{prefix}/assets/a.svg"),
                    "{address} {site:?}"
                );
                assert_eq!(
                    resolve(&address, &companion_url),
                    format!("{prefix}/blog/hello/page.js"),
                    "{address} {site:?}"
                );
            }
        }
    }
}

#[test]
fn the_homepage_and_files_have_one_base_under_every_policy() {
    use PageUrlStyle::{Ignore, NoTrailingSlash, TrailingSlash};
    for style in [TrailingSlash, NoTrailingSlash, Ignore] {
        for redirect in [true, false] {
            let site = site("/site", style, redirect);
            let home = DocumentBase::of_page(Path::new("index.html"), &site);
            assert_eq!(home.url_to(Path::new("a.svg")).unwrap(), "./a.svg");
            let named = DocumentBase::of_page(Path::new("about.html"), &site);
            assert_eq!(named.url_to(Path::new("a.svg")).unwrap(), "./a.svg");
        }
    }
    let feed = DocumentBase::of_file(Path::new("blog/feed.xml"));
    assert_eq!(
        feed.url_to(Path::new("assets/a.svg")).unwrap(),
        "../assets/a.svg"
    );
    assert_eq!(feed.url_to(Path::new("blog/a.svg")).unwrap(), "./a.svg");
}

#[test]
fn both_url_forms_encode_each_component_once() {
    let output = Path::new("café #1/50% & 'x'.js");
    let encoded = "caf%C3%A9%20%231/50%25%20%26%20%27x%27.js";
    let directory = DocumentBase::of_file(Path::new("blog/feed.xml"));
    assert_eq!(directory.url_to(output).unwrap(), format!("../{encoded}"));
    let origin = DocumentBase::Origin("/my%20site".to_owned());
    assert_eq!(
        origin.url_to(output).unwrap(),
        format!("/my%20site/{encoded}")
    );
}

#[cfg(unix)]
#[test]
fn a_url_never_replaces_non_utf8_components() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let asset = Path::new("_moth/js").join(OsString::from_vec(b"bad-\xFF.js".to_vec()));
    let error = relative_url(Path::new("_moth/js/glue"), &asset).unwrap_err();
    assert_eq!(error.kind, InfrastructureFailureKind::Internal);
}

#[test]
fn a_directory_is_no_output() {
    let directory = Path::new("_moth/js/glue");
    let error = relative_url(directory, directory).unwrap_err();
    assert_eq!(error.kind, InfrastructureFailureKind::Internal);
}
