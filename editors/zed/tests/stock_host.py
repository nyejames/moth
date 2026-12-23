"""Open an isolated development projection in the pinned Zed desktop host."""

import concurrent.futures
import json
import os
from pathlib import Path
import plistlib
import re
import subprocess
import sys
import time
import tomllib
from urllib.parse import urlsplit

VERSION = "1.33.0"
REVISION = "3b41dc26161f439597e42a189131869c46775d8c"
FIXTURES = Path(__file__).resolve().parents[2] / "tests" / "fixtures"

FIXTURE_CASES = {
    "source-structure.moth": ("Moth", ("html", "moth-markdown"), {
        28: ("Cards", "Decks"), 38: ("Details", "Summary"),
    }),
    "mixed-templates.mtf": ("Moth Template", ("html", "css", "moth-markdown"), {
        0: ("plain", "clear"), 1: ("Details", "Summary"), 2: ("Sibling", "Another"),
        4: ("solid", "ridge"), 5: ("listing", "excerpt"),
    }),
    "code-listings.mtf": ("Moth Template", (
        "moth", "moth-markdown", "html", "markdown", "markdown-inline", "toml", "json", "yaml",
        "css", "c", "sql", "javascript", "typescript", "python", "rust", "bash",
    ), {
        0: ("42", "43"), 1: ("tea", "ale"), 6: ("inline", "sample"), 14: ("enabled", "allowed"),
        16: ("42", "43"), 17: ("42", "43"), 19: ("1rem", "2rem"), 20: ("42", "43"),
        21: ("42", "43"), 22: ("42", "43"), 23: ("42", "43"), 25: ("42", "43"),
        27: ("42", "43"), 28: ("café", "cafè"),
    }),
    "moth-markdown.mtf": ("Moth Template", ("html", "moth-markdown"), {
        32: ("literal", "printed"), 54: ("override", "fragment"),
    }),
    "preferences.mon": ("MON", (), {2: ("true", "false")}),
}

COMPLETION_EDITS = {
    "source-structure.moth": {43: ("true", "false")},
    "mixed-templates.mtf": {7: ("keep", "hold")},
    "code-listings.mtf": {12: ("block", "piece")},
    "moth-markdown.mtf": {9: ("second", "latter")},
    "preferences.mon": {1: ("Café", "Cafè")},
}

# Tree-sitter returns ordered half-open intervals; at least one must have
# unequal endpoints, regardless of the layer's enclosing host span.
POSITIVE_INCLUDE = r"included_ranges:\[[^\]\n]*?(?P<point>\(\d+, \d+\))\.\.(?!(?P=point))\(\d+, \d+\)"

INCLUDED_RANGE_WITNESSES = {
    "mixed-templates.mtf": {
        "five HTML article intervals": "language:Moth Guest html, range:(1, 7)..(1, 152), "
        "included_ranges:[(0, 0)..(0, 16), (0, 28)..(0, 46), (0, 53)..(0, 62), (0, 69)..(0, 74), (0, 135)..(0, 145)]",
        "independent HTML sibling": "language:Moth Guest html, range:(2, 7)..(2, 54), included_ranges:[(0, 0)..(0, 47)]",
        "inline CSS with two holes": "language:Moth Guest css, range:(4, 15)..(4, 74), "
        "included_ranges:[(0, 0)..(0, 8), (0, 16)..(0, 45), (0, 52)..(0, 59)]",
        "Markdown child in the article": "language:Moth Guest moth-markdown, range:(1, 86)..(1, 141), "
        "included_ranges:[(0, 0)..(0, 55)]",
        "literal HTML brackets": "language:Moth Guest html, range:(5, 68)..(5, 103), included_ranges:[(0, 0)..(0, 35)]",
    },
    "moth-markdown.mtf": {
        "both implicit Markdown expression markers": "language:Moth Guest moth-markdown, range:(0, 0)..(59, 0), "
        "included_ranges:[(0, 0)..(32, 0), (32, 0)..(32, 1), (32, 11)..(32, 12),",
    },
}

TRACE_ERROR = re.compile(
    r"failed to (?:load|compile) (?:grammar|query)|query error|error parsing text|installing extension html", re.I
)


def compile_grammars(extension, grammars, clang, smoke):
    # Match the pinned stock builder. The separate CLI test cannot invoke the
    # graphical Install Dev Extension action; the WASIs are test artefacts.
    output = extension / "grammars"
    output.mkdir()
    origins = {(grammar["repository"], grammar["rev"]) for grammar in grammars.values()}
    if len(origins) != 1:
        raise ValueError("Expected one local Git source for the projected grammars")
    origin, revision = origins.pop()
    repository = urlsplit(origin)
    if repository.scheme != "file" or repository.netloc:
        raise ValueError("Expected a local projected grammar repository")
    checkout = smoke / "source"
    git_env = {name: value for name, value in os.environ.items() if not name.startswith("GIT_")}
    git_env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1", GIT_ATTR_NOSYSTEM="1")
    subprocess.run(["git", "init", "--quiet", "--template=", checkout], env=git_env, check=True)
    git = ["git", "-C", checkout, "-c", f"core.attributesFile={os.devnull}", "-c", "core.autocrlf=false"]
    subprocess.run([*git, "fetch", "--quiet", "--depth=1", "--no-tags", origin, revision], env=git_env, check=True)
    subprocess.run([*git, "checkout", "--quiet", "--detach", "FETCH_HEAD"], env=git_env, check=True)

    def compile_grammar(item):
        name, grammar = item
        source = checkout / grammar["path"] / "src"
        scanner = source / "scanner.c"
        subprocess.run([*clang, "-fPIC", "-shared", "-Os", f"-Wl,--export=tree_sitter_{name}",
                        "-Wl,--max-memory=4294967296", "-o", output / f"{name}.wasm", "-I", source,
                        source / "parser.c", *([scanner] if scanner.is_file() else [])], check=True)

    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
        list(pool.map(compile_grammar, grammars.items()))


def wait_for_layers(process, log, expected=None, start=0, reload=None, boundary=None):
    deadline = time.monotonic() + 15
    while True:
        text = log.read_text(encoding="utf-8") if log.is_file() else ""
        trace = text[start:].rpartition("\n")[0]
        if boundary is not None:
            before_boundary, marker, _ = trace.partition(boundary)
            missing = [] if marker else ["subsequent saved-edit reparse"]
            if marker:
                text = text[:start] + before_boundary
        else:
            if reload is not None:
                heading, first_range = reload
                _, marker, trace = trace.rpartition(f"{heading}, invalidated ranges:[{first_range}")
                # Registry rediscovery is not the first pass over the saved edit.
                trace = trace.partition(heading)[0] if marker else ""
            missing = [description for description, pattern in expected.items() if not re.search(pattern, trace)]
        errors = [line for line in text.splitlines() if TRACE_ERROR.search(line)]
        if errors:
            raise RuntimeError("\n".join(errors))
        if not missing:
            return text
        if process.poll() is not None or time.monotonic() >= deadline:
            raise RuntimeError(f"Zed did not observe {', '.join(missing)}. See {log}")
        time.sleep(0.05)


def saved_edit(original, edits):
    lines = original.split(b"\n")
    first_range = None
    for row, (before, after) in sorted(edits.items()):
        before, after = before.encode(), after.encode()
        line = lines[row]
        if line.count(before) != 1:
            raise ValueError(f"Expected one {before!r} on row {row}")
        if first_range is None:
            column = line.index(before)
            first_range = f"({row}, {column})..({row}, {column + len(after)})"
        lines[row] = line.replace(before, after, 1)
    return b"\n".join(lines), first_range


def write_saved_edit(file, content):
    # Replace atomically so the watcher cannot read a partially written file.
    replacement = file.with_suffix(".reload")
    replacement.write_bytes(content)
    replacement.replace(file)


def main(projection, app):
    contents = app / "Contents"
    with (contents / "Info.plist").open("rb") as source:
        info = plistlib.load(source)
    if info["CFBundleShortVersionString"] != VERSION:
        raise ValueError(f"Expected stock Zed {VERSION}")
    binary = contents / "MacOS" / info["CFBundleExecutable"]
    if "WASI_SDK_PATH" in os.environ:
        sdk = Path(os.environ["WASI_SDK_PATH"])
        if (sdk / "VERSION").read_text(encoding="utf-8").splitlines()[0] != "34.0":
            raise ValueError("Expected WASI SDK 34.0, the pinned Zed builder toolchain")
        clang = [sdk / "bin" / "clang"]
    else:
        brew_clang = Path("/opt/homebrew/opt/llvm/bin/clang")
        sysroot = Path("/opt/homebrew/share/wasi-sysroot")
        if not brew_clang.is_file() or not sysroot.is_dir():
            raise ValueError("Set WASI_SDK_PATH or install Homebrew llvm, wasi-libc and wasi-runtimes")
        clang = [brew_clang, "--target=wasm32-wasip1", f"--sysroot={sysroot}"]
    extension = projection / "extension"
    manifest = tomllib.loads((extension / "extension.toml").read_text(encoding="utf-8"))

    smoke = projection / "stock-host-test"
    smoke.mkdir()
    compile_grammars(extension, manifest["grammars"], clang, smoke)
    for name in FIXTURE_CASES:
        verify_fixture(binary, extension, manifest["id"], smoke / name, name)
    print(f"Stock Zed {VERSION}: first frames and saved reparses witnessed three committed roots and 16 guest roles.")


def verify_fixture(binary, extension, extension_id, smoke, name):
    language, guests, edits = FIXTURE_CASES[name]
    data = smoke / "data"
    home = smoke / "home"
    project = smoke / "project"
    config = data / "config"
    installed = data / "extensions" / "installed"
    for directory in (home, project, config, installed):
        directory.mkdir(parents=True)
    (installed / extension_id).symlink_to(extension, target_is_directory=True)
    (config / "settings.json").write_text(json.dumps({
        "auto_update": False, "telemetry": {"diagnostics": False, "metrics": False},
        "auto_install_extensions": {"html": False},
        "disable_ai": True, "theme": "One Dark",
    }), encoding="utf-8")
    original = (FIXTURES / name).read_bytes() if name != "preferences.mon" else (
        'settings = (\n    name = "Café 🦋",\n    flags = [true],\n)\n'.encode()
    )
    file = project / name
    file.write_bytes(original)
    changed, first_range = saved_edit(original, edits)
    probe, probe_range = saved_edit(changed, COMPLETION_EDITS[name])
    lines = original.split(b"\n")
    end = (len(lines) - 1, len(lines[-1]))
    heading = f'reparse. file:Some("{name}")'
    root = f"language:{language}, range:(0, 0)..{end}, included_ranges:[(0, 0)..{end}]"
    layers = {f"{name} root": re.escape(root)}
    for guest in guests:
        fragment = re.escape(f"language:Moth Guest {guest}, range:")
        layers[f"{name} guest {guest}"] = fragment + r"[^\n]+, " + POSITIVE_INCLUDE
    if name == "code-listings.mtf":
        inline = f"{name} guest markdown-inline"
        layers[inline] = re.escape(
            "language:Moth Guest markdown-inline, range:(5, 4)..(6, 27), included_ranges:[(0, 0)..(1, 27)]"
        )
    includes = INCLUDED_RANGE_WITNESSES.get(name, {})
    initial = {description: r"(?:create|existing|update) layer\. " + pattern
               for description, pattern in layers.items()}
    initial.update({"pinned build": REVISION, "desktop first frame": "Rendered first frame", name: re.escape(heading)})
    if name == "code-listings.mtf":
        inline_attempt = initial[inline]
        # Cold discovery can log the paragraph before the inline grammar has
        # loaded. The saved warm-up edit below must still produce its real range.
        initial[inline] = re.escape(
            "parse step depth:2, range:(5, 4)..(6, 27), language:Moth Guest markdown-inline"
        )
    retained = layers | {description: re.escape(fragment) for description, fragment in includes.items()}
    committed = {description: r"existing layer\. " + pattern for description, pattern in retained.items()}
    env = dict(os.environ, HOME=str(home), ZED_STATELESS="1", ZED_LOG="language::syntax_map=trace")
    log = home / "Library" / "Logs" / "Zed" / "Zed.log"
    # The pinned trace has no buffer ID on layer lines. Separate stock profiles
    # attribute each nonempty layer to one fixture without rebuilding its WASIs.
    with (smoke / "stdio.log").open("wb") as stdio:
        process = subprocess.Popen([binary, "--user-data-dir", data, project, file],
                                   env=env, stdout=stdio, stderr=stdio)
        try:
            text = wait_for_layers(process, log, initial)
            if name == "code-listings.mtf":
                # Stock Zed can resolve the nested grammar amid other cold
                # loads without rediscovering its body. A real edit inside
                # the Markdown paragraph discovers it before the next edit.
                warm, warm_range = saved_edit(original, {6: ("continued", "proceeded")})
                write_saved_edit(file, warm)
                text = wait_for_layers(process, log, {inline: inline_attempt}, start=len(text),
                                       reload=(heading, warm_range))
            write_saved_edit(file, changed)
            # Only existing reads an already committed tree. It still precedes
            # parsing the edit itself, so wait for the next edit to start before
            # checking for errors in this pass. The probe is not a success claim.
            text = wait_for_layers(process, log, committed, start=len(text), reload=(heading, first_range))
            write_saved_edit(file, probe)
            wait_for_layers(process, log, start=len(text), boundary=f"{heading}, invalidated ranges:[{probe_range}")
            index = json.loads((data / "extensions" / "index.json").read_text(encoding="utf-8"))
            if not index["extensions"][extension_id]["dev"]:
                raise RuntimeError("Zed did not load the projected source as a development extension")
            print(f"{name}: existing {language} root; guests: {', '.join(guests) or 'none'}. Native trace: {log}")
            for description, fragment in includes.items():
                print(f"{description}: {fragment}")
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit("Usage: python3 stock_host.py <fresh projection dir> <Zed.app>")
    main(*(Path(arg).resolve() for arg in sys.argv[1:]))
