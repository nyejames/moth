//! Tests for dev-server HTTP routing, including live reload and successful and failed builds.

use super::{PreparedResponse, handle_connection_with_timeouts, prepare_static_response};
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_tests::test_support::{WORKER_COMPLETION_DEADLINE, await_worker_completion};
use crate::projects::dev_server::sse::broadcast_generation;
use crate::projects::dev_server::state::{BuildState, DevServerState};
use crate::projects::routing::parse_html_site_config;
use crate::projects::settings::Config;
use std::fs;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// How long a partial request may hold its worker thread before the read timeout frees it.
const PARTIAL_REQUEST_DEADLINE: Duration = Duration::from_secs(1);

fn bind_loopback_listener() -> Option<TcpListener> {
    match TcpListener::bind("127.0.0.1:0") {
        Ok(listener) => Some(listener),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => None,
        Err(error) => panic!("should bind test listener: {error}"),
    }
}

/// Build a published state with captured artifacts when the output directory exists.
fn configure_build_state(
    output_dir: &Path,
    entry_page_rel: Option<PathBuf>,
    last_build_ok: bool,
) -> BuildState {
    let mut build_state = BuildState::new(output_dir.to_path_buf());
    build_state.last_build_ok = last_build_ok;
    build_state.entry_page_rel = entry_page_rel;
    build_state.served_artifacts = if output_dir.exists() {
        crate::projects::dev_server::build_loop::capture_served_artifacts(output_dir)
            .expect("capture served artifacts")
    } else {
        Arc::default()
    };
    build_state.served_html_entries =
        crate::projects::dev_server::static_files::validated_html_entries(
            output_dir,
            &build_state.served_artifacts,
            &build_state
                .served_artifacts
                .keys()
                .cloned()
                .collect::<Vec<_>>(),
        );
    build_state
}

fn configure_failed_build_state(
    output_dir: &Path,
    last_error_html: &str,
    entry_page_rel: Option<PathBuf>,
) -> BuildState {
    let mut build_state = configure_build_state(output_dir, entry_page_rel, false);
    build_state.last_error_html = Some(last_error_html.to_owned());
    build_state.last_build_version = 9;
    build_state
}

/// Publish a successful build state whose HTML site config uses `origin`.
fn state_with_origin(root: PathBuf, output_dir: &Path, origin: &str) -> Arc<DevServerState> {
    let mut build_state =
        configure_build_state(output_dir, Some(PathBuf::from("index.html")), true);
    let mut config = Config::new(root);
    config
        .builder_settings
        .set_string("html", "origin", String::from(origin), None);
    let mut strings = StringTable::new();
    build_state.html_site_config =
        parse_html_site_config(&config, &mut DiagnosticStringBuilder::new(&mut strings))
            .expect("decoded origin should parse");

    let state = DevServerState::new(output_dir.to_path_buf());
    *state
        .build_state
        .lock()
        .expect("build-state lock should be available") = build_state;
    Arc::new(state)
}

/// Serve exactly `request_count` loopback requests from one state.
fn spawn_loopback_request_server(
    listener: TcpListener,
    state: Arc<DevServerState>,
    request_count: usize,
    timeout: Duration,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        for _ in 0..request_count {
            let (stream, _) = listener.accept().expect("should accept client");
            handle_connection_with_timeouts(stream, Arc::clone(&state), timeout, timeout)
                .expect("request should succeed");
        }
    })
}

#[cfg(unix)]
#[test]
fn unrepresentable_output_name_serves_html_with_reload_only() {
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let output_dir = root.join("dev");
    fs::create_dir_all(&output_dir).expect("should create output dir");
    fs::write(output_dir.join("a*b.html"), "<html><body>raw</body></html>")
        .expect("should write a page whose name the output writer rejects");

    let build_state = configure_build_state(&output_dir, None, true);
    assert!(
        build_state.served_html_entries.is_empty(),
        "an invalid output component cannot be a published entry"
    );

    match prepare_static_response("/a*b.html", None, &build_state) {
        PreparedResponse::Text {
            status_line, body, ..
        } => {
            assert_eq!(status_line, "200 OK");
            assert!(body.contains("<body>raw"));
            assert!(body.contains("new EventSource("));
            assert!(!body.contains("globalThis.__moth_record_entry_failure"));
        }
        PreparedResponse::Bytes { .. } => panic!("html page should be served as text"),
        PreparedResponse::Redirect { .. } => panic!("html page should not redirect"),
    }
}

#[test]
fn html_assets_only_receive_report_hooks_when_published_as_entries() {
    let output = tempfile::tempdir().expect("should create output dir");
    for name in ["page.htm", "page.html"] {
        fs::write(
            output.path().join(name),
            "<html><head></head><body>page</body></html>",
        )
        .expect("should write page");
    }
    let build_state = configure_build_state(output.path(), None, true);
    assert!(!build_state.served_html_entries.contains("page.htm"));
    assert!(build_state.served_html_entries.contains("page.html"));

    for (name, reportable) in [("page.htm", false), ("page.html", true)] {
        let PreparedResponse::Text {
            status_line,
            content_type,
            body,
        } = prepare_static_response(&format!("/{name}"), None, &build_state)
        else {
            panic!("HTML asset should be served as text");
        };
        assert_eq!(status_line, "200 OK");
        assert_eq!(content_type, "text/html; charset=utf-8");
        assert!(
            body.contains("new EventSource("),
            "{name} must retain live reload"
        );
        assert_eq!(
            body.contains("globalThis.__moth_record_entry_failure"),
            reportable,
            "report hooks must match the published entry set for {name}"
        );
        assert!(body.contains("<body>page</body>"));
    }
}

#[test]
fn authored_dev_client_marker_does_not_suppress_generated_page_injection() {
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let output_dir = root.join("dev");
    fs::create_dir_all(&output_dir).expect("should create output dir");
    fs::write(
        output_dir.join("index.html"),
        "<html><head><!-- moth-dev-client --><script>bootstrap()</script></head><body>Hello</body></html>",
    )
    .expect("should write page with an authored marker");

    let build_state = configure_build_state(&output_dir, Some(PathBuf::from("index.html")), true);

    match prepare_static_response("/", None, &build_state) {
        PreparedResponse::Text {
            status_line, body, ..
        } => {
            assert_eq!(status_line, "200 OK");
            assert_eq!(
                body.matches("new EventSource(").count(),
                1,
                "every pristine generated page installs exactly one dev client"
            );
            assert_eq!(
                body.matches("<!-- moth-dev-client -->").count(),
                2,
                "the authored marker is retained beside the installed client"
            );
            let hook = body
                .find("globalThis.__moth_record_entry_failure")
                .expect("generated page installs the startup report hook");
            let bootstrap = body
                .find("bootstrap()")
                .expect("authored bootstrap present");
            assert!(
                hook < bootstrap,
                "the dev client must run before authored bootstrap scripts"
            );
        }
        PreparedResponse::Bytes { .. } => panic!("html page should be served as text"),
        PreparedResponse::Redirect { .. } => panic!("root page should not redirect"),
    }
}

#[test]
fn nested_html_request_uses_stored_error_page_during_failed_build() {
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let output_dir = root.join("dev");
    fs::create_dir_all(output_dir.join("docs/basics")).expect("should create docs output dir");
    fs::write(
        output_dir.join("docs/basics/index.html"),
        "<html><body>stale success</body></html>",
    )
    .expect("should write stale html");

    let error_html = "<html><body>compiler exploded</body></html>";
    let build_state =
        configure_failed_build_state(&output_dir, error_html, Some(PathBuf::from("index.html")));

    match prepare_static_response("/docs/basics/", None, &build_state) {
        PreparedResponse::Text {
            status_line,
            content_type,
            body,
        } => {
            assert_eq!(status_line, "200 OK");
            assert_eq!(content_type, "text/html; charset=utf-8");
            assert!(body.contains("compiler exploded"));
            assert!(!body.contains("stale success"));
        }
        PreparedResponse::Bytes { .. } => {
            panic!("nested html route should render stored error page")
        }
        PreparedResponse::Redirect { .. } => {
            panic!("nested html route should not redirect in this scenario")
        }
    }
}

#[test]
fn failed_build_keeps_css_js_and_image_assets_reachable() {
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let output_dir = root.join("dev");
    fs::create_dir_all(output_dir.join("styles")).expect("should create styles dir");
    fs::create_dir_all(output_dir.join("scripts")).expect("should create scripts dir");
    fs::create_dir_all(output_dir.join("images")).expect("should create images dir");
    fs::write(output_dir.join("styles/site.css"), "body { color: red; }")
        .expect("should write css");
    fs::write(output_dir.join("scripts/app.js"), "console.log('hello');").expect("should write js");
    fs::write(output_dir.join("images/icon.png"), [0x89, b'P', b'N', b'G'])
        .expect("should write png");

    let build_state = configure_failed_build_state(
        &output_dir,
        "<html><body>error</body></html>",
        Some(PathBuf::from("index.html")),
    );

    match prepare_static_response("/styles/site.css", None, &build_state) {
        PreparedResponse::Bytes { body, content_type } => {
            assert_eq!(content_type, "text/css; charset=utf-8");
            assert_eq!(body.as_slice(), b"body { color: red; }");
        }
        PreparedResponse::Text { .. } => panic!("css request should keep serving the asset"),
        PreparedResponse::Redirect { .. } => panic!("css request should not redirect"),
    }

    match prepare_static_response("/scripts/app.js", None, &build_state) {
        PreparedResponse::Bytes { body, content_type } => {
            assert_eq!(content_type, "application/javascript; charset=utf-8");
            assert_eq!(body.as_slice(), b"console.log('hello');");
        }
        PreparedResponse::Text { .. } => panic!("js request should keep serving the asset"),
        PreparedResponse::Redirect { .. } => panic!("js request should not redirect"),
    }

    match prepare_static_response("/images/icon.png", None, &build_state) {
        PreparedResponse::Bytes { body, content_type } => {
            assert_eq!(content_type, "image/png");
            assert_eq!(body.as_slice(), &[0x89, b'P', b'N', b'G']);
        }
        PreparedResponse::Text { .. } => panic!("image request should keep serving the asset"),
        PreparedResponse::Redirect { .. } => panic!("image request should not redirect"),
    }
}

#[test]
fn failed_build_traversal_request_still_returns_not_found() {
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let output_dir = root.join("dev");
    fs::create_dir_all(&output_dir).expect("should create output dir");
    let build_state = configure_failed_build_state(
        &output_dir,
        "<html><body>error</body></html>",
        Some(PathBuf::from("index.html")),
    );

    match prepare_static_response("/../secret.txt", None, &build_state) {
        PreparedResponse::Text {
            status_line,
            content_type,
            body,
        } => {
            assert_eq!(status_line, "404 NOT FOUND");
            assert_eq!(content_type, "text/plain; charset=utf-8");
            assert_eq!(body, "Not Found");
        }
        PreparedResponse::Bytes { .. } => panic!("traversal request should return not found"),
        PreparedResponse::Redirect { .. } => panic!("traversal request should not redirect"),
    }
}

#[test]
fn root_request_uses_failed_build_error_page_without_entry_page() {
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let output_dir = root.join("dev");
    fs::create_dir_all(&output_dir).expect("should create output dir");
    let build_state =
        configure_failed_build_state(&output_dir, "<html><body>root error</body></html>", None);

    match prepare_static_response("/", None, &build_state) {
        PreparedResponse::Text {
            status_line,
            content_type,
            body,
        } => {
            assert_eq!(status_line, "200 OK");
            assert_eq!(content_type, "text/html; charset=utf-8");
            assert!(body.contains("root error"));
        }
        PreparedResponse::Bytes { .. } => {
            panic!("root request should render the failed-build page")
        }
        PreparedResponse::Redirect { .. } => panic!("root request should not redirect"),
    }
}

#[test]
fn redirects_are_returned_even_during_failed_build() {
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let output_dir = root.join("dev");
    fs::create_dir_all(output_dir.join("about")).expect("should create about output dir");
    fs::write(
        output_dir.join("about/index.html"),
        "<html><body>about</body></html>",
    )
    .expect("should write page");
    let build_state = configure_failed_build_state(
        &output_dir,
        "<html><body>build failed</body></html>",
        Some(PathBuf::from("index.html")),
    );

    match prepare_static_response("/about", Some("x=1"), &build_state) {
        PreparedResponse::Redirect { location } => {
            assert_eq!(location, "/about/?x=1");
        }
        PreparedResponse::Text { .. } | PreparedResponse::Bytes { .. } => {
            panic!("canonical page redirects should run before failed-build html substitution")
        }
    }
}

#[test]
fn rapid_loopback_ping_requests_do_not_stall_request_handling() {
    let Some(listener) = bind_loopback_listener() else {
        return;
    };
    let address = listener
        .local_addr()
        .expect("listener should report bound address");
    let server_thread = spawn_loopback_request_server(
        listener,
        Arc::new(DevServerState::new(PathBuf::from("dev"))),
        5,
        Duration::from_millis(100),
    );

    for _ in 0..5 {
        let response = loopback_get(address, "/__moth/ping");
        assert!(response.contains("200 OK"));
        assert!(response.ends_with("ok"));
    }

    server_thread.join().expect("server thread should finish");
}

#[test]
fn partial_loopback_requests_time_out_without_stalling_worker_threads() {
    let Some(listener) = bind_loopback_listener() else {
        return;
    };
    let address = listener
        .local_addr()
        .expect("listener should report bound address");
    let state = Arc::new(DevServerState::new(PathBuf::from("dev")));
    let (done_sender, done_receiver) = mpsc::channel();

    let server_state = Arc::clone(&state);
    let server_thread = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("should accept client");
        handle_connection_with_timeouts(
            stream,
            server_state,
            Duration::from_millis(50),
            Duration::from_millis(50),
        )
        .expect("partial request should time out cleanly");
        done_sender
            .send(())
            .expect("server thread should signal completion");
    });

    let _client = TcpStream::connect(address).expect("client should connect");
    // The 50ms read timeout is the contract: a partial request must free its worker inside this
    // bound instead of holding it until the client goes away.
    await_worker_completion(
        "partial-request server",
        &done_receiver,
        server_thread,
        PARTIAL_REQUEST_DEADLINE,
    );
}

fn loopback_get(address: std::net::SocketAddr, request_target: &str) -> String {
    let mut client = TcpStream::connect(address).expect("client should connect");
    client
        .write_all(format!("GET {request_target} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes())
        .expect("client should send request");
    let mut response = String::new();
    client
        .read_to_string(&mut response)
        .expect("client should read response");
    response
}

#[test]
fn prefixed_event_stream_serves_same_origin_generations_without_cross_origin_grant() {
    let Some(listener) = bind_loopback_listener() else {
        return;
    };
    let temp_root = tempfile::tempdir().expect("should create temp dir");
    let root = temp_root.path().to_path_buf();
    let output_dir = root.join("dev");
    fs::create_dir_all(&output_dir).expect("should create output dir");
    let state = state_with_origin(root, &output_dir, "/docs");
    let generation = 7;
    state
        .build_state
        .lock()
        .expect("build-state lock should be available")
        .last_build_version = generation;

    let event_request = "GET /docs/__moth/events HTTP/1.1\r\n\
                         Host: localhost\r\n\
                         Accept: text/event-stream\r\n";
    let same_origin = loopback_response(
        &listener,
        &state,
        &format!("{event_request}\r\n"),
        ResponseEnd::Generation,
    );
    let cross_origin = loopback_response(
        &listener,
        &state,
        &format!("{event_request}Origin: http://other.example\r\n\r\n"),
        ResponseEnd::Generation,
    );

    let same_origin_headers = headers_without_cors(&same_origin);
    let cross_origin_headers = headers_without_cors(&cross_origin);
    let mut lines = same_origin_headers.lines();
    assert_eq!(lines.next(), Some("HTTP/1.1 200 OK"));
    let mut content_type = None;
    for line in lines {
        let (name, value) = line.split_once(':').expect("expected an HTTP header");
        if name.eq_ignore_ascii_case("content-type") {
            content_type = Some(value.trim());
        }
    }
    assert_eq!(content_type, Some("text/event-stream"));
    assert_eq!(cross_origin_headers, same_origin_headers);

    // The reload client compares the event data with the page's generation as text.
    let expected_generation = generation.to_string();
    assert_eq!(
        first_generation(&same_origin),
        Some(expected_generation.as_str())
    );
    assert_eq!(
        first_generation(&cross_origin),
        Some(expected_generation.as_str())
    );

    let outside_prefix = loopback_response(
        &listener,
        &state,
        "GET /__moth/events HTTP/1.1\r\nHost: localhost\r\n\r\n",
        ResponseEnd::Eof,
    );
    headers_without_cors(&outside_prefix);
    assert!(outside_prefix.starts_with("HTTP/1.1 404 NOT FOUND\r\n"));
    assert!(outside_prefix.ends_with("Not Found (Outside Origin)"));
}

fn headers_without_cors(response: &str) -> &str {
    let (headers, _) = response
        .split_once("\r\n\r\n")
        .expect("response should have HTTP headers");
    for line in headers.lines().skip(1) {
        let (name, _) = line.split_once(':').expect("expected an HTTP header");
        let cors_prefix = b"Access-Control-";
        let prefix = name.as_bytes().get(..cors_prefix.len());
        assert!(
            !prefix.is_some_and(|prefix| prefix.eq_ignore_ascii_case(cors_prefix)),
            "unexpected CORS header: {line}"
        );
    }
    headers
}

enum ResponseEnd {
    Generation,
    Eof,
}

fn loopback_response(
    listener: &TcpListener,
    state: &Arc<DevServerState>,
    request: &str,
    response_end: ResponseEnd,
) -> String {
    let address = listener
        .local_addr()
        .expect("listener should report address");
    let mut client = TcpStream::connect(address).expect("client should connect");
    client
        .write_all(request.as_bytes())
        .expect("client should send request");

    let (stream, _) = listener.accept().expect("should accept client");
    let (done_sender, done_receiver) = mpsc::channel();
    let server_state = Arc::clone(state);
    let server_thread = thread::spawn(move || {
        let timeout = Duration::from_millis(200);
        let result = handle_connection_with_timeouts(stream, server_state, timeout, timeout);
        done_sender
            .send(())
            .expect("HTTP handler should signal completion");
        result
    });

    let response = read_bounded_response(&mut client, response_end);
    drop(client);

    // The handler notices the closed peer on a write, so wake it until it exits rather than
    // waiting for production keep-alives or assuming the first write will see the disconnect.
    let deadline = Instant::now() + WORKER_COMPLETION_DEADLINE;
    loop {
        broadcast_generation(state);
        let remaining = deadline.saturating_duration_since(Instant::now());
        match done_receiver.recv_timeout(remaining.min(Duration::from_millis(10))) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => assert!(
                Instant::now() < deadline,
                "HTTP handler for {request:?} did not exit after closing the client and waking the handler"
            ),
        }
    }
    let handler_result = server_thread.join().expect("HTTP handler should finish");
    let response =
        response.unwrap_or_else(|error| panic!("could not read response to {request:?}: {error}"));
    handler_result.expect("HTTP handler should succeed");
    response
}

fn read_bounded_response(client: &mut TcpStream, response_end: ResponseEnd) -> io::Result<String> {
    let deadline = Instant::now() + WORKER_COMPLETION_DEADLINE;
    let mut buffer = [0; 8192];
    let mut length = 0;
    loop {
        if length == buffer.len() {
            return Err(io::Error::other("HTTP response exceeded the test byte cap"));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "HTTP response did not finish before the deadline",
            ));
        }
        client.set_read_timeout(Some(remaining))?;
        let received = client.read(&mut buffer[length..])?;
        if received == 0 {
            if matches!(response_end, ResponseEnd::Generation) {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "event stream closed before sending a complete generation",
                ));
            }
            break;
        }
        length += received;
        if matches!(response_end, ResponseEnd::Generation)
            && std::str::from_utf8(&buffer[..length])
                .is_ok_and(|response| first_generation(response).is_some())
        {
            break;
        }
    }
    let response = std::str::from_utf8(&buffer[..length]).map_err(io::Error::other)?;
    Ok(response.to_owned())
}

fn first_generation(response: &str) -> Option<&str> {
    let (_, body) = response.split_once("\r\n\r\n")?;
    body.split_inclusive("\n\n").find_map(|event| {
        event
            .strip_suffix("\n\n")?
            .strip_prefix("event: generation\ndata: ")
    })
}

#[test]
fn encoded_loopback_targets_resolve_and_redirect_with_encoded_locations() {
    let Some(listener) = bind_loopback_listener() else {
        return;
    };
    let address = listener
        .local_addr()
        .expect("listener should report bound address");
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let output_dir = root.join("dev");
    fs::create_dir_all(output_dir.join("docs")).expect("should create docs dir");
    fs::write(output_dir.join("docs/hello world.txt"), "spaced asset")
        .expect("should write spaced asset");
    fs::create_dir_all(output_dir.join("about us")).expect("should create page dir");
    fs::write(output_dir.join("about us/index.html"), "<h1>about</h1>").expect("should write page");

    let state = state_with_origin(root, &output_dir, "/Café docs/%20");
    let server_thread =
        spawn_loopback_request_server(listener, state, 5, Duration::from_millis(200));

    let asset_response = loopback_get(address, "/Caf%c3%a9%20docs/%2520/docs/hello%20world.txt");
    assert!(
        asset_response.starts_with("HTTP/1.1 200 OK"),
        "{asset_response}"
    );
    assert!(asset_response.ends_with("spaced asset"), "{asset_response}");

    let redirect_response = loopback_get(address, "/Caf%C3%A9%20docs/%2520/about%20us");
    assert!(
        redirect_response.starts_with("HTTP/1.1 302 FOUND"),
        "{redirect_response}"
    );
    assert!(
        redirect_response.contains("Location: /Caf%C3%A9%20docs/%2520/about%20us/\r\n"),
        "{redirect_response}"
    );

    let malformed_response = loopback_get(address, "/Caf%C3%A9%20docs/%2520/bad%FF.txt");
    assert!(
        malformed_response.starts_with("HTTP/1.1 400 BAD REQUEST"),
        "{malformed_response}"
    );

    let root_response = loopback_get(address, "/");
    assert!(
        root_response.contains("Location: /Caf%C3%A9%20docs/%2520/\r\n"),
        "{root_response}"
    );

    let outside_origin = loopback_get(address, "/Caf%C3%A9%20docs/%2520%2Fdocs/hello%20world.txt");
    assert!(
        outside_origin.starts_with("HTTP/1.1 404 NOT FOUND"),
        "{outside_origin}"
    );

    server_thread.join().expect("server thread should finish");
}

#[test]
fn bare_origin_redirects_to_the_trailing_slash_root_and_keeps_the_query() {
    let Some(listener) = bind_loopback_listener() else {
        return;
    };
    let address = listener
        .local_addr()
        .expect("listener should report bound address");
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let output_dir = root.join("dev");
    fs::create_dir_all(&output_dir).expect("should create output dir");
    fs::write(
        output_dir.join("index.html"),
        "<html><body><a href=\"docs/\">docs</a></body></html>",
    )
    .expect("should write root page");

    let state = state_with_origin(root, &output_dir, "/café docs");
    let server_thread =
        spawn_loopback_request_server(listener, state, 6, Duration::from_millis(200));

    // Lowercase escape spelling is valid in a request and redirects to the canonical origin.
    let bare_response = loopback_get(address, "/caf%c3%a9%20docs");
    assert!(
        bare_response.starts_with("HTTP/1.1 302 FOUND"),
        "{bare_response}"
    );
    assert!(
        bare_response.contains("Location: /caf%C3%A9%20docs/\r\n"),
        "{bare_response}"
    );

    let query_response = loopback_get(address, "/caf%C3%A9%20docs?tab=docs");
    assert!(
        query_response.starts_with("HTTP/1.1 302 FOUND"),
        "{query_response}"
    );
    assert!(
        query_response.contains("Location: /caf%C3%A9%20docs/?tab=docs\r\n"),
        "{query_response}"
    );

    // Percent-encoded query data is valid request text and must survive the redirect unchanged.
    let encoded_query_response = loopback_get(address, "/caf%C3%A9%20docs?tab=a%20b&ref=caf%C3%A9");
    assert!(
        encoded_query_response.starts_with("HTTP/1.1 302 FOUND"),
        "{encoded_query_response}"
    );
    assert!(
        encoded_query_response.contains("Location: /caf%C3%A9%20docs/?tab=a%20b&ref=caf%C3%A9\r\n"),
        "{encoded_query_response}"
    );

    let origin_root_response = loopback_get(address, "/caf%C3%A9%20docs/");
    assert!(
        origin_root_response.starts_with("HTTP/1.1 200 OK"),
        "{origin_root_response}"
    );
    assert!(
        origin_root_response.contains("<a href=\"docs/\">docs</a>"),
        "{origin_root_response}"
    );

    // A longer path is outside the origin, not a bare-origin redirect candidate.
    let outside_origin_response = loopback_get(address, "/caf%C3%A9%20docsx");
    assert!(
        outside_origin_response.starts_with("HTTP/1.1 404 NOT FOUND"),
        "{outside_origin_response}"
    );

    let unrelated_root_response = loopback_get(address, "/");
    assert!(
        unrelated_root_response.starts_with("HTTP/1.1 302 FOUND"),
        "{unrelated_root_response}"
    );
    assert!(
        unrelated_root_response.contains("Location: /caf%C3%A9%20docs/\r\n"),
        "{unrelated_root_response}"
    );

    server_thread.join().expect("server thread should finish");
}

#[test]
fn raw_control_characters_in_request_targets_are_rejected() {
    let Some(listener) = bind_loopback_listener() else {
        return;
    };
    let address = listener
        .local_addr()
        .expect("listener should report bound address");
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let output_dir = root.join("dev");
    fs::create_dir_all(&output_dir).expect("should create output dir");
    fs::write(output_dir.join("index.html"), "<html></html>").expect("should write root page");

    let state = state_with_origin(root, &output_dir, "/café docs");
    let server_thread =
        spawn_loopback_request_server(listener, state, 2, Duration::from_millis(200));

    // Both targets are bare-origin redirects whose query would otherwise reach the `Location`
    // header with the raw control byte intact.
    for request_target in [
        "/caf%C3%A9%20docs?tab=a\u{0}b",
        "/caf%C3%A9%20docs?tab=a\u{7f}b",
    ] {
        let response = loopback_get(address, request_target);
        assert!(
            response.starts_with("HTTP/1.1 400 BAD REQUEST"),
            "{request_target:?} should be rejected: {response:?}"
        );
    }

    server_thread.join().expect("server thread should finish");
}

#[test]
fn request_target_split_keeps_encoded_hash_and_drops_fragment() {
    assert_eq!(
        super::split_request_target("/docs/a%23b/index.html?x=1#anchor"),
        ("/docs/a%23b/index.html", Some("x=1"))
    );
    assert_eq!(
        super::split_request_target("/docs#fragment"),
        ("/docs", None)
    );
    assert_eq!(super::split_request_target("/"), ("/", None));
}
