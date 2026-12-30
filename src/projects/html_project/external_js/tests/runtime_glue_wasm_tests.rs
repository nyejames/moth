//! Executes scalar Wasm glue in Node using real modules and a controlled asset transport.

use super::super::{generate_module_glue, is_glue_module_output_path};
use crate::backends::js::external_module_export_glue_function_name;
use crate::build_system::build::{FileKind, build_project};
use crate::builder_surface::PackageOrigin;
use crate::builder_surface::external_import_providers::provider::PreparedWasmAsset;
use crate::compiler_frontend::Flag;
use crate::compiler_frontend::build_config::BuildConfigInputSet;
use crate::compiler_frontend::builtins::error_codes::BuiltinErrorCode;
use crate::compiler_frontend::compiler_errors::CompilationOutcome;
use crate::compiler_frontend::compiler_messages::DiagnosticDiscoveryStops;
use crate::compiler_frontend::external_packages::{
    ExternalAbiType, ExternalAccessKind, ExternalFunctionDef, ExternalFunctionId,
    ExternalFunctionLowerings, ExternalJsLowering, ExternalNumericContract, ExternalPackageId,
    ExternalPackageRegistry, ExternalParameter, ExternalReturnSlot, ExternalSuspension,
    external_returns,
};
use crate::compiler_frontend::module_compilation::ModuleExternalImport;
use crate::compiler_frontend::paths::resource_identity::PortableResourcePath;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;
use crate::compiler_tests::integration_test_runner::assertions::{
    execute_html_harness_for_test, extract_executable_scripts, run_node_script,
};
use crate::projects::html_project::document_base::DocumentBase;
use crate::projects::html_project::html_project_builder::HtmlProjectBuilder;
use crate::projects::html_project::tests::test_support::{
    create_test_module, non_js_runtime_asset_import,
};
use moth_lexical::numeric::fixed_scalar::FixedScalar::{self, F32, F64, I32, I64, U32, U64};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[test]
fn wasm_glue_awaits_shared_assets_and_preserves_scalar_carriers() {
    let temp = tempfile::tempdir().unwrap();
    let mut registry = ExternalPackageRegistry::new();
    let helper = Arc::new(assemble(
        PathBuf::from("_moth/wasm-helpers/scalar.wasm"),
        "scalar.wat",
        include_str!("../../external_wat/scalar.wat"),
        17,
        None,
    ));
    let primary = wasm_import(
        &mut registry,
        "@test/scalars",
        "café #%.wat",
        r#"(module
            (import "@moth/scalar" "min_i32" (func $min (param i32 i32) (result i32)))
            (func (export "i\22\5c\00 café") (param i32) (result i32) local.get 0)
            (func (export "__proto__") (param i32) (result i32) local.get 0)
            (func (export "i64") (param i64) (result i64) local.get 0)
            (func (export "__moth_wasm_exports0") (param i64) (result i64) local.get 0)
            (func (export "lt_s") (param i64 i64) (result i32) local.get 0 local.get 1 i64.lt_s)
            (func (export "lt_u") (param i64 i64) (result i32) local.get 0 local.get 1 i64.lt_u)
            (func (export "f32") (param f32) (result f32) local.get 0)
            (func (export "f64") (param f64) (result f64) local.get 0)
            (export "min" (func $min)))"#,
        34,
        Some(Arc::clone(&helper)),
    );
    let secondary = wasm_import(
        &mut registry,
        "@test/secondary",
        "second.wat",
        r#"(module
            (import "@moth/scalar" "min_i32" (func $min (param i32 i32) (result i32)))
            (export "then" (func $min)))"#,
        51,
        Some(helper),
    );
    let alias = ModuleExternalImport {
        package_id: registry
            .register_package("@test/alias", PackageOrigin::ProjectLocal)
            .unwrap(),
        runtime_asset: primary.runtime_asset.clone(),
        required_runtime_imports: Vec::new(),
    };

    let raw_i32 = "i\"\\\0 café";
    let mut functions: Vec<_> = [
        ("signed_32", raw_i32, &[I32][..], Some(I32)),
        ("unsigned_32", "__proto__", &[U32][..], Some(U32)),
        ("signed_64", "i64", &[I64][..], Some(I64)),
        ("unsigned_64", "__moth_wasm_exports0", &[U64][..], Some(U64)),
        ("signed_less", "lt_s", &[I64, I64][..], Some(I32)),
        ("unsigned_less", "lt_u", &[U64, U64][..], Some(I32)),
        ("single", "f32", &[F32][..], Some(F32)),
        ("double", "f64", &[F64][..], Some(F64)),
        ("min", "min", &[I32, I32][..], Some(I32)),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, (name, export, parameters, result))| {
        register_export(
            &mut registry,
            primary.package_id,
            index as u32,
            (name, export, parameters, result),
        )
    })
    .collect();
    functions.push(register_export(
        &mut registry,
        alias.package_id,
        9,
        ("alias", raw_i32, &[I32], Some(I32)),
    ));
    functions.push(register_export(
        &mut registry,
        secondary.package_id,
        10,
        ("min", "then", &[I32, I32], Some(I32)),
    ));
    write_glue_fixture(
        temp.path(),
        &registry,
        &[primary, alias, secondary],
        &functions,
    );

    run_node(
        temp.path(),
        r#"import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

globalThis.events = [];
globalThis.fetch = async (url) => {
    const relative = url.pathname.slice(new URL("./", import.meta.url).pathname.length);
    events.push(`${relative}${url.search}`);
    return new Response(await readFile(url));
};
const instantiate = WebAssembly.instantiate;
WebAssembly.instantiate = async (...args) => {
    const result = await instantiate(...args);
    events.push("instance ready");
    return result;
};

const { default: [i32, u32, i64, u64, ltS, ltU, f32, f64, min, alias, thenMin] } =
    await import("./nested/entry.mjs");
for (const value of [-2147483648, 2147483647]) assert.equal(i32(value), value);
for (const value of [0, 2147483648, 4294967295]) assert.equal(u32(value), value);
assert.equal(alias(-2147483648), -2147483648);
assert.equal(i32(-0), 0);
assert.equal(u32(-0), 0);
const signedMin = -(2n ** 63n);
const signedMax = 2n ** 63n - 1n;
const unsignedMax = 2n ** 64n - 1n;
for (const value of [signedMin, signedMax]) assert.equal(i64(value), value);
for (const value of [0n, 2n ** 63n, unsignedMax]) assert.equal(u64(value), value);
const argument = (event, value) => { events.push(event); return value; };
assert.equal(ltS(argument("left", signedMin), argument("right", signedMax)), 1);
assert.equal(ltU(unsignedMax, 2n ** 63n), 0);
assert.equal(ltU(2n ** 63n, unsignedMax), 1);
for (const value of [-0, 2 ** -149, -(2 ** -149), Math.fround(0.1)]) assert.equal(f32(value), value);
for (const value of [-0, Number.MIN_VALUE, -Number.MIN_VALUE, Number.MAX_VALUE]) assert.equal(f64(value), value);
assert.equal(min(-17, 11), -17);
assert.equal(thenMin(93, -2147483648), -2147483648);
assert.deepEqual(events, [
    "_moth/wasm-helpers/scalar.wasm?v=0000000000000011", "instance ready",
    "_moth/wasm/caf%C3%A9%20%23%25-fixture.wasm?v=0000000000000022", "instance ready",
    "_moth/wasm/second-fixture.wasm?v=0000000000000033", "instance ready",
    "entry", "left", "right",
]);
"#,
        &[],
    );
}

#[test]
fn wasm_glue_startup_failure_reports_once_and_stops_the_importing_entry() {
    let temp = tempfile::tempdir().unwrap();
    let mut registry = ExternalPackageRegistry::new();
    let import = wasm_import(
        &mut registry,
        "@test/scalars",
        "scalars.wat",
        r#"(module (func (export "get") (result i32) i32.const 9))"#,
        1,
        None,
    );
    let function = register_export(
        &mut registry,
        import.package_id,
        0,
        ("get", "get", &[], Some(I32)),
    );
    write_glue_fixture(temp.path(), &registry, &[import], &[function]);
    let script = r#"import assert from "node:assert/strict";

globalThis.events = [];
const missing = process.argv[2] === "missing";
globalThis.fetch = async (url) => {
    events.push(url.pathname.split("/").at(-1));
    return missing ? new Response(null, { status: 404 }) : new Response(new Uint8Array([0]));
};
let reportedError;
globalThis.__moth_record_startup_fault = (category, error) => {
    events.push(category);
    reportedError = error;
    throw new Error("reporting hook failed");
};
await assert.rejects(import("./nested/entry.mjs"), (error) => {
    if (missing) {
        assert.match(error.message, /scalars-fixture\.wasm.*HTTP 404/);
    } else {
        assert.ok(error instanceof WebAssembly.CompileError);
    }
    assert.equal(error, reportedError);
    return true;
});
assert.deepEqual(events, ["scalars-fixture.wasm", "startup_fault"]);
"#;
    run_node(temp.path(), script, &["missing"]);
    run_node(temp.path(), script, &["invalid"]);
}

#[test]
fn wasm_glue_attributes_native_traps_only_in_development() {
    let project = tempfile::tempdir().unwrap();
    write_fixture(
        project.path(),
        "@config.moth",
        "[in project_name:wasm_trap_attribution]\n",
    );
    write_fixture(
        project.path(),
        "@entry.moth",
        "@bindings/probe.wat check_status\n\ncheck_status(1)\n",
    );
    let source = concat!(
        "(module\r\n",
        "  ;; @moth.sig decoy {status I32}\r\n",
        "  (func (export \"a-decoy\") (param i32) unreachable)\r\n",
        "  (; café ;) (; @moth.sig check_status {status I32} ;)\r\n",
        "  (func (export \"check-status\") (param i32)\r\n",
        "    local.get 0 if unreachable end))\r\n",
    );
    let moved = source.replace("(; @moth.sig", "\r\n    (; @moth.sig");
    for (flags, text, line, column) in [
        (&[][..], source, "4", "17"),
        (&[][..], moved.as_str(), "5", "8"),
        (&[Flag::Release][..], moved.as_str(), "", ""),
    ] {
        write_fixture(project.path(), "bindings/probe.wat", text);
        let mut stops = DiagnosticDiscoveryStops::NONE;
        let build = match build_project(
            &HtmlProjectBuilder::new(),
            project.path().to_str().unwrap(),
            flags,
            &BuildConfigInputSet::new(),
            &mut stops,
        )
        .unwrap_or_else(|never| match never {})
        .unwrap()
        {
            CompilationOutcome::Success { value, .. } => value,
            CompilationOutcome::Diagnosed(reports) => {
                panic!("unexpected {flags:?} build rejection: {reports:?}")
            }
        };

        let generated = tempfile::tempdir().unwrap();
        write_fixture(generated.path(), "package.json", r#"{"type":"module"}"#);
        let mut glue_path = None;
        for output in &build.project.output_files {
            let path = output.relative_output_path();
            match output.file_kind() {
                FileKind::Wasm(bytes) => write_fixture(generated.path(), path, bytes),
                FileKind::Js(source) if is_glue_module_output_path(path) => {
                    write_fixture(generated.path(), path, source);
                    glue_path = Some(portable_path_text(path));
                }
                _ => {}
            }
        }

        run_node(
            generated.path(),
            r#"import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

globalThis.fetch = async (url) => new Response(await readFile(url));

// Observe the engine's original exception on the native side of the generated wrapper.
let original;
let freeze = false;
const instantiate = WebAssembly.instantiate;
WebAssembly.instantiate = async (...args) => {
    const { instance } = await instantiate(...args);
    const trap = instance.exports["check-status"];
    return { instance: { exports: { "check-status": (status) => {
        try {
            return trap(status);
        } catch (error) {
            original = error;
            if (freeze) Object.freeze(error);
            throw error;
        }
    } } } };
};

const [glue, line, column] = process.argv.slice(2);
const [checkStatus] = Object.values(await import(`./${glue}`));
checkStatus(0);
const location = {file: "bindings/probe.wat", line: Number(line), column: Number(column)};
for (freeze of [false, true]) {
    assert.throws(() => checkStatus(1), (error) => {
        assert.equal(error, original);
        assert.ok(error instanceof WebAssembly.RuntimeError);
        assert.equal(error.message, "unreachable");
        assert.deepEqual(error.__moth_location, line && !freeze ? location : undefined);
        return true;
    });
}
"#,
            &[
                glue_path.as_deref().expect("the trap needs glue"),
                line,
                column,
            ],
        );
    }
}

#[test]
fn discarded_wasm_float_success_is_still_a_fatal_integrity_fault() {
    let project = tempfile::tempdir().unwrap();
    write_fixture(
        project.path(),
        "@config.moth",
        "[in project_name:discarded_wat_float]\n",
    );
    write_fixture(
        project.path(),
        "@entry.moth",
        "@ratio.wat ratio\n\nio.line(\"before\")\nratio(0.0, 0.0)\nio.line(\"after\")\n",
    );
    write_fixture(
        project.path(),
        "ratio.wat",
        r#"(module
            ;; @moth.sig ratio {left F32, right F32 -> F32}
            (func (export "ratio") (param f32 f32) (result f32)
              local.get 0 local.get 1 f32.div))"#,
    );
    let mut stops = DiagnosticDiscoveryStops::NONE;
    let mut build = match build_project(
        &HtmlProjectBuilder::new(),
        project.path().to_str().unwrap(),
        &[],
        &BuildConfigInputSet::new(),
        &mut stops,
    )
    .unwrap_or_else(|never| match never {})
    .unwrap()
    {
        CompilationOutcome::Success { value, .. } => value,
        CompilationOutcome::Diagnosed(reports) => panic!("unexpected build rejection: {reports:?}"),
    };
    let output = execute_html_harness_for_test(&mut build).unwrap();
    assert_eq!(output.console_lines(), ["before"]);
    assert_eq!(
        output.runtime_error_message(),
        Some(BuiltinErrorCode::FloatBoundaryNonFinite.default_message())
    );
}

#[test]
fn linked_core_math_and_ordinary_wat_share_page_readiness_without_sharing_bindings() {
    let project = tempfile::tempdir().unwrap();
    write_fixture(
        project.path(),
        "@config.moth",
        "[in project_name:core_math_wasm_selection]\n",
    );
    write_fixture(
        project.path(),
        "@entry.moth",
        r#"@core/math min
@helper bound, weighted, weighted_again

observe {
    label String, value F64 -> F64
:
    io.line(label)
    return value
}

left F64 = 4.0
right F64 = 9.0
first = min(observe("left", left), observe("right", right))
second = bound(left, right)
third = weighted(left, right)
fourth = weighted_again(right, left)
io.line([:selected [first], [second], [third], [fourth]])
"#,
    );
    write_fixture(
        project.path(),
        "helper/@package.moth",
        r#"@core/math min, max, clamp

$export
@offset.wat offset_min as weighted, adjusted_min as weighted_again

$export
bound {
    left F64, right F64 -> F64
:
    return clamp(max(left, right), min(left, right), left)
}
"#,
    );
    // Both providers export "min" and "max" with the same physical signature.
    // The ordinary exports deliberately produce different values and require a third asset.
    write_fixture(
        project.path(),
        "helper/offset.wat",
        r#"(module
          (import "@moth/scalar" "min_i32" (func $min (param i32 i32) (result i32)))
          ;; @moth.sig offset_min {left F64, right F64 -> F64}
          (func $offset (export "min") (param f64 f64) (result f64)
            local.get 0 i32.trunc_f64_s
            local.get 1 i32.trunc_f64_s
            call $min f64.convert_i32_s
            local.get 1 f64.add)
          ;; @moth.sig adjusted_min {left F64, right F64 -> F64}
          (func (export "max") (param f64 f64) (result f64)
            local.get 0 local.get 1 call $offset
            local.get 0 f64.add))"#,
    );
    write_fixture(
        project.path(),
        "nested/@entry.moth",
        r#"@helper bound, weighted

left F64 = 3.0
right F64 = 8.0
selected = bound(left, right)
adjusted = weighted(left, right)
io.line([:nested [selected], [adjusted]])
"#,
    );

    let math_path = "_moth/wasm-helpers/math/f64.wasm";
    let helper_path = "_moth/wasm-helpers/scalar.wasm";
    let ordinary_path = "_moth/wasm/helper/offset.wasm";
    let assets = [math_path, helper_path, ordinary_path];
    let generated = stage_wasm_pages(project.path(), &[], &assets);
    let run_page = |entry, expected_output| {
        run_wasm_page(
            generated.path(),
            entry,
            expected_output,
            &assets,
            Some((ordinary_path, helper_path)),
        );
    };
    run_page("index.mjs", "left\nright\nselected 4, 4, 13, 17");
    run_page("nested/index.mjs", "nested 3, 11");

    // Substitute only the trusted F64 bytes. The alternate values prove that all three Math
    // exports execute, and the unchanged ordinary values prove that same-carrier exports are distinct.
    let substitute = assemble(
        PathBuf::from(math_path),
        "replacement.wat",
        r#"(module
          (func (export "min") (param f64 f64) (result f64)
            local.get 0 local.get 1 f64.sub)
          (func (export "max") (param f64 f64) (result f64)
            local.get 1 local.get 0 f64.sub)
          (func (export "clamp") (param f64 f64 f64) (result f64)
            local.get 0 local.get 1 f64.const 2 f64.mul f64.add
            local.get 2 f64.const 3 f64.mul f64.add))"#,
        0,
        None,
    );
    write_fixture(generated.path(), substitute.output_path, substitute.bytes);
    run_page("index.mjs", "left\nright\nselected -5, 7, 13, 17");
}

#[test]
fn hosted_math_kernels_execute_with_exact_results_in_both_profiles() {
    for (family, scalars) in [
        ("integers", &["i32", "u32", "i64", "u64"][..]),
        ("floats", &["f32", "f64"][..]),
    ] {
        // Reuse the integration oracle. The additional contract here is that every
        // selected native export contributes to execution in both build profiles.
        let case = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("tests/cases/core_math_generic_{family}_runtime"));
        let expectations: toml::Table =
            toml::from_str(&fs::read_to_string(case.join("expect.toml")).unwrap()).unwrap();
        let expected = expectations["backends"]["html"]["rendered_output_exact"]
            .as_str()
            .unwrap();
        let paths = scalars
            .iter()
            .map(|s| format!("_moth/wasm-helpers/math/{s}.wasm"))
            .collect::<Vec<_>>();
        let assets = paths.iter().map(String::as_str).collect::<Vec<_>>();
        let project = tempfile::tempdir().unwrap();
        write_fixture(
            project.path(),
            "@config.moth",
            "[in project_name:math_execution]\n",
        );
        fs::copy(
            case.join("input/@entry.moth"),
            project.path().join("@entry.moth"),
        )
        .unwrap();
        for flags in [&[][..], &[Flag::Release][..]] {
            let generated = stage_wasm_pages(project.path(), flags, &assets);
            run_wasm_page(generated.path(), "index.mjs", expected, &assets, None);
        }
    }
}

fn stage_wasm_pages(project: &Path, flags: &[Flag], assets: &[&str]) -> tempfile::TempDir {
    let mut stops = DiagnosticDiscoveryStops::NONE;
    let build = match build_project(
        &HtmlProjectBuilder::new(),
        project.to_str().unwrap(),
        flags,
        &BuildConfigInputSet::new(),
        &mut stops,
    )
    .unwrap_or_else(|never| match never {})
    .unwrap()
    {
        CompilationOutcome::Success { value, .. } => value,
        CompilationOutcome::Diagnosed(reports) => panic!("unexpected build rejection: {reports:?}"),
    };

    let generated = tempfile::tempdir().unwrap();
    write_fixture(generated.path(), "package.json", r#"{"type":"module"}"#);
    let mut wasm_outputs = Vec::new();
    for output in &build.project.output_files {
        let path = output.relative_output_path();
        match output.file_kind() {
            FileKind::Wasm(bytes) => {
                wasm_outputs.push(path);
                write_fixture(generated.path(), path, bytes);
            }
            FileKind::Js(source) => write_fixture(generated.path(), path, source),
            FileKind::Html(html) if build.project.entry_pages.iter().any(|page| page == path) => {
                let source = extract_executable_scripts(html).unwrap().module.unwrap();
                write_fixture(generated.path(), path.with_extension("mjs"), source);
            }
            _ => {}
        }
    }
    wasm_outputs.sort_unstable();
    let mut expected = assets.iter().map(Path::new).collect::<Vec<_>>();
    expected.sort_unstable();
    assert_eq!(
        wasm_outputs, expected,
        "one emitted copy of each Wasm asset"
    );
    generated
}

fn run_wasm_page(
    directory: &Path,
    entry: &str,
    expected_output: &str,
    assets: &[&str],
    dependency: Option<(&str, &str)>,
) {
    let script = r#"import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { relative, sep } from "node:path";
import { fileURLToPath } from "node:url";

const [entry, expectedOutput, assets, dependency] = process.argv.slice(2);
const expectedAssets = JSON.parse(assets).sort();
const [consumer, helper] = JSON.parse(dependency) ?? [];
const calls = new Set();
const workspace = fileURLToPath(new URL("./", import.meta.url));
const fetched = [];
const fetchedBytes = new WeakMap();
globalThis.fetch = async (url) => {
    const asset = relative(workspace, fileURLToPath(url)).split(sep).join("/");
    fetched.push(asset);
    const response = new Response(await readFile(url), { headers: { "Content-Type": "application/wasm" } });
    const arrayBuffer = response.arrayBuffer.bind(response);
    response.arrayBuffer = async () => {
        const bytes = await arrayBuffer();
        fetchedBytes.set(bytes, asset);
        return bytes;
    };
    return response;
};

const ready = [];
const instantiate = WebAssembly.instantiate;
WebAssembly.instantiate = async (bytes, imports) => {
    const asset = fetchedBytes.get(bytes);
    assert.ok(asset, "instantiate must use the emitted asset bytes");
    if (asset === consumer) assert.ok(ready.includes(helper), "consumer must wait for its helper");
    const result = await instantiate(bytes, imports);
    ready.push(asset);
    if (!asset.startsWith("_moth/wasm-helpers/math/")) return result;
    const exports = {};
    for (const [name, native] of Object.entries(result.instance.exports)) {
        exports[name] = (...args) => {
            const value = native(...args);
            calls.add(`${asset}:${name}`);
            return value;
        };
    }
    return { instance: { exports } };
};

const output = [];
function record(text) {
    assert.deepEqual(ready.toSorted(), expectedAssets, "entry ran before its assets were ready");
    output.push(text);
}
console.log = (...args) => record(args.map(String).join(" "));
globalThis.document = { getElementById: () => ({ insertAdjacentHTML: (_, html) => record(html) }) };
await import(`./${entry}`);
assert.deepEqual(fetched.sort(), expectedAssets, "fetch each demanded asset once per page");
assert.deepEqual(ready.sort(), expectedAssets, "instantiate each demanded asset once per page");
assert.equal(output.join("\n"), expectedOutput);
for (const asset of expectedAssets) {
    if (!asset.startsWith("_moth/wasm-helpers/math/")) continue;
    for (const name of ["min", "max", "clamp"]) {
        assert.ok(calls.has(`${asset}:${name}`), `${asset}: ${name} never executed`);
    }
}
"#;
    run_node(
        directory,
        script,
        &[
            entry,
            expected_output,
            &serde_json::to_string(assets).unwrap(),
            &serde_json::to_string(&dependency).unwrap(),
        ],
    );
}

fn assemble(
    output_path: PathBuf,
    source_name: &str,
    wat: &str,
    fingerprint: u64,
    helper: Option<Arc<PreparedWasmAsset>>,
) -> PreparedWasmAsset {
    let source = wast::parser::ParseBuffer::new(wat).unwrap();
    let wast::Wat::Module(mut module) = wast::parser::parse(&source).unwrap() else {
        panic!("fixture must be a core Wasm module");
    };
    PreparedWasmAsset {
        logical_source_path: PortableResourcePath::from_relative_logical_path(Path::new(
            source_name,
        ))
        .unwrap(),
        output_path,
        bytes: module.encode().unwrap(),
        source_map: Vec::new(),
        helper,
        fingerprint,
    }
}

fn wasm_import(
    registry: &mut ExternalPackageRegistry,
    package: &str,
    source_name: &str,
    wat: &str,
    fingerprint: u64,
    helper: Option<Arc<PreparedWasmAsset>>,
) -> ModuleExternalImport {
    let mut asset = non_js_runtime_asset_import("wasm", Path::new("/project").join(source_name));
    asset.wasm = Some(Arc::new(assemble(
        PathBuf::from(asset.origin.logical_path().as_str()),
        source_name,
        wat,
        fingerprint,
        helper,
    )));
    ModuleExternalImport {
        package_id: registry
            .register_package(package, PackageOrigin::ProjectLocal)
            .unwrap(),
        runtime_asset: Some(asset),
        required_runtime_imports: Vec::new(),
    }
}

fn register_export(
    registry: &mut ExternalPackageRegistry,
    package_id: ExternalPackageId,
    index: u32,
    binding: (&str, &str, &[FixedScalar], Option<FixedScalar>),
) -> ExternalFunctionId {
    let (name, export_name, parameters, result) = binding;
    let function = ExternalFunctionId::Synthetic(index);
    registry
        .register_function_in_package(
            package_id,
            function,
            ExternalFunctionDef {
                name: name.to_owned(),
                parameters: parameters
                    .iter()
                    .map(|scalar| ExternalParameter {
                        language_type: ExternalAbiType::Fixed(*scalar).into(),
                        access_kind: ExternalAccessKind::Shared,
                    })
                    .collect(),
                return_contract: external_returns(
                    result
                        .into_iter()
                        .map(|scalar| ExternalReturnSlot::fresh(ExternalAbiType::Fixed(scalar)))
                        .collect(),
                    None,
                ),
                const_eval: None,
                numeric_contract: ExternalNumericContract::Unknown,
                suspension: ExternalSuspension::Unknown,
                lowerings: ExternalFunctionLowerings {
                    js: Some(ExternalJsLowering::ExternalModuleExport {
                        export_name: export_name.to_owned(),
                    }),
                },
            },
        )
        .unwrap();
    function
}

fn write_glue_fixture(
    directory: &Path,
    registry: &ExternalPackageRegistry,
    imports: &[ModuleExternalImport],
    functions: &[ExternalFunctionId],
) {
    let entry = Path::new("nested/entry.mjs");
    let module = create_test_module(PathBuf::from("@entry.moth"), &mut StringTable::new());
    let result = generate_module_glue(
        &module,
        imports,
        &functions.iter().copied().collect(),
        registry,
        &BTreeSet::new(),
        &DocumentBase::of_file(entry),
        false,
    )
    .unwrap();
    for output in result.glue_output_files {
        let FileKind::Js(source) = output.file_kind() else {
            panic!("glue has to be a JavaScript module");
        };
        write_fixture(directory, output.relative_output_path(), source);
    }
    for import in imports {
        let identity = import.runtime_asset.as_ref().unwrap();
        let asset = identity.wasm.as_ref().unwrap();
        write_fixture(directory, &asset.output_path, &asset.bytes);
        if let Some(helper) = &asset.helper {
            write_fixture(directory, &helper.output_path, &helper.bytes);
        }
    }
    let wrappers = functions
        .iter()
        .map(|id| external_module_export_glue_function_name(*id))
        .collect::<Vec<_>>()
        .join(", ");
    let preamble = result.bundle_import_preamble.unwrap();
    write_fixture(directory, "package.json", r#"{"type":"module"}"#);
    write_fixture(
        directory,
        entry,
        format!("{preamble}events.push('entry');\nexport default [{wrappers}];\n"),
    );
}

fn write_fixture(directory: &Path, path: impl AsRef<Path>, content: impl AsRef<[u8]>) {
    let path = directory.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn run_node(directory: &Path, script: &str, arguments: &[&str]) {
    let driver = "driver.mjs";
    let args = serde_json::to_string(arguments).unwrap();
    write_fixture(
        directory,
        driver,
        format!("process.argv.push(...{args});\n{script}"),
    );
    run_node_script(&directory.join(driver), directory)
        .expect("generated Wasm glue failed in Node");
}
