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

VERSION = "1.30.2"
REVISION = "610ea4b8de1c6e887f03563f067278002f41256e"
FIXTURES = Path(__file__).resolve().parents[2] / "tests" / "fixtures"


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
        subprocess.run([clang, "-fPIC", "-shared", "-Os", f"-Wl,--export=tree_sitter_{name}",
                        "-Wl,--max-memory=4294967296", "-o", output / f"{name}.wasm", "-I", source,
                        source / "parser.c", *([scanner] if scanner.is_file() else [])], check=True)

    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
        list(pool.map(compile_grammar, grammars.items()))


def wait_for_layers(process, log, expected, start=0):
    deadline = time.monotonic() + 15
    while True:
        text = log.read_text(encoding="utf-8") if log.is_file() else ""
        missing = [description for description, fragment in expected.items() if fragment not in text[start:]]
        if not missing:
            return text
        if process.poll() is not None or time.monotonic() >= deadline:
            raise RuntimeError(f"Zed did not observe {', '.join(missing)}. See {log}")
        time.sleep(0.05)


def main(projection, app):
    contents = app / "Contents"
    with (contents / "Info.plist").open("rb") as source:
        info = plistlib.load(source)
    if info["CFBundleShortVersionString"] != VERSION:
        raise ValueError(f"Expected stock Zed {VERSION}")
    binary = contents / "MacOS" / info["CFBundleExecutable"]
    sdk = Path(os.environ["WASI_SDK_PATH"])
    if (sdk / "VERSION").read_text(encoding="utf-8").splitlines()[0] != "34.0":
        raise ValueError("Expected WASI SDK 34.0, the pinned Zed builder toolchain")
    clang = sdk / "bin" / "clang"
    extension = projection / "extension"
    manifest = tomllib.loads((extension / "extension.toml").read_text(encoding="utf-8"))

    smoke = projection / "stock-host-test"
    smoke.mkdir()
    compile_grammars(extension, manifest["grammars"], clang, smoke)
    data = smoke / "data"
    home = smoke / "home"
    project = smoke / "project"
    config = data / "config"
    installed = data / "extensions" / "installed"
    for directory in (home, project, config, installed):
        directory.mkdir(parents=True)
    (installed / manifest["id"]).symlink_to(extension, target_is_directory=True)
    (config / "settings.json").write_text(json.dumps({
        "auto_update": False, "telemetry": {"diagnostics": False, "metrics": False},
        "auto_install_extensions": {"html": False},
        "disable_ai": True, "theme": "One Dark",
    }), encoding="utf-8")
    roots = {
        "source-structure.moth": "Moth", "mixed-templates.mtf": "Moth Template",
        "code-listings.mtf": "Moth Template", "moth-markdown.mtf": "Moth Template", "preferences.mon": "MON",
    }
    for name in roots:
        if name != "preferences.mon":
            (project / name).write_bytes((FIXTURES / name).read_bytes())
    mon = project / "preferences.mon"
    mon.write_text('settings = (\n    name = "Café 🦋",\n    flags = [true],\n)\n', encoding="utf-8")
    log = home / "Library" / "Logs" / "Zed" / "Zed.log"
    expected = {"pinned build": REVISION, "desktop first frame": "Rendered first frame"}
    for name, language in roots.items():
        lines = (project / name).read_bytes().split(b"\n")
        end = (len(lines) - 1, len(lines[-1]))
        expected[name] = f'reparse. file:Some("{name}")'
        expected[f"{name} root"] = f"create layer. language:{language}, range:(0, 0)..{end}"
    for guest in ("html", "css", "moth-markdown", "moth", "markdown", "markdown-inline", "toml", "json", "yaml",
                  "c", "sql", "javascript", "typescript", "python", "rust", "bash"):
        expected[f"guest {guest}"] = f"create layer. language:Moth Guest {guest},"
    expected.update({
        "five HTML article intervals": "language:Moth Guest html, range:(1, 7)..(1, 152), "
        "included_ranges:[(0, 0)..(0, 16), (0, 28)..(0, 46), (0, 53)..(0, 62), (0, 69)..(0, 74), (0, 135)..(0, 145)]",
        "independent HTML sibling": "language:Moth Guest html, range:(2, 7)..(2, 54), included_ranges:[(0, 0)..(0, 47)]",
        "inline CSS with two holes": "language:Moth Guest css, range:(4, 15)..(4, 74), "
        "included_ranges:[(0, 0)..(0, 8), (0, 16)..(0, 45), (0, 52)..(0, 59)]",
        "Markdown child in the article": "language:Moth Guest moth-markdown, range:(1, 86)..(1, 141), "
        "included_ranges:[(0, 0)..(0, 55)]",
        "both implicit Markdown expression markers": "(32, 0)..(32, 1), (32, 11)..(32, 12)",
        "literal HTML brackets": "language:Moth Guest html, range:(5, 80)..(5, 115), included_ranges:[(0, 0)..(0, 35)]",
    })
    env = dict(os.environ, HOME=str(home), ZED_STATELESS="1", ZED_LOG="language::syntax_map=trace")
    with (smoke / "stdio.log").open("wb") as stdio:
        process = subprocess.Popen([binary, "--user-data-dir", data, project, *(project / name for name in roots)],
                                   env=env, stdout=stdio, stderr=stdio)
        try:
            text = wait_for_layers(process, log, expected)
            # A reused layer proves the initial MON parse survived. A create
            # trace alone is emitted before parsing, even for a failed parse.
            mon.write_text(mon.read_text(encoding="utf-8").replace("[true]", "[false]"), encoding="utf-8")
            text = wait_for_layers(process, log, {
                "saved MON edit reloaded": 'reparse. file:Some("preferences.mon")',
                "previous MON tree reused": "existing layer. language:MON, range:(0, 0)..(4, 0)",
            }, start=len(text))
            index = json.loads((data / "extensions" / "index.json").read_text(encoding="utf-8"))
            if not index["extensions"][manifest["id"]]["dev"]:
                raise RuntimeError("Zed did not load the projected source as a development extension")
            errors = [line for line in text.splitlines()
                      if re.search(r"(?:failed to (?:load|compile) (?:grammar|query)|query error|error parsing text|installing extension html)", line, re.I)]
            if errors:
                raise RuntimeError("\n".join(errors))
            print(f"Stock Zed {VERSION}: first frame, three roots and 16 guest roles loaded.")
            for description in ("five HTML article intervals", "independent HTML sibling", "inline CSS with two holes",
                                "Markdown child in the article", "literal HTML brackets"):
                print(f"{description}: {expected[description]}")
            print(f"Native trace: {log}")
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
