"""Checks every point of the contract in docs/cli.md."""
import functools
import hashlib
import http.server
import json
import os
import platform
import re
import subprocess
import tarfile
import tempfile
import threading
import traceback
import zipfile
from pathlib import Path

WINDOWS = os.name == "nt"

UGLY = "fn  main( ) {let x=1;}\n"
CLEAN = "fn main() {\n    let x = 1;\n}\n"
BROKEN = "fn ok() {}\n\nfn main( {\n"


class Box:
    """A temporary directory, and arf running in it."""

    def __init__(self, arf, root):
        self.arf, self.root = arf, root
        self.cargo_arf = Path(arf[0]).with_name("cargo-arf" + Path(arf[0]).suffix)

    def write(self, name, text):
        p = self.root / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(text if isinstance(text, bytes) else text.encode())
        return p

    def __call__(self, *args, stdin="", cwd=".", program=None, **env):
        p = subprocess.run([*(program or self.arf), *map(str, args)], cwd=self.root / cwd, capture_output=True,
                           timeout=60, input=stdin if isinstance(stdin, bytes) else stdin.encode(),
                           env={**os.environ, **env})
        return p.returncode, p.stdout.decode(errors="replace"), p.stderr.decode(errors="replace")

    def cargo(self, *args, cwd="."):
        """`cargo arf`, started by cargo."""
        path = os.pathsep.join([str(self.cargo_arf.parent), os.environ["PATH"]])
        return self("arf", *args, cwd=cwd, program=["cargo"], PATH=path)

    def unformatted(self, *args, cwd="."):
        """The files that `cargo arf --check` lists."""
        code, out, err = self.cargo("--check", *args, cwd=cwd)
        assert code in (0, 1), err
        return sorted(line.replace("\\", "/") for line in out.splitlines())


def eq(actual, expected, what):
    assert actual == expected, f"{what}: expected {expected!r}, got {actual!r}"


def test_summary_and_quiet(b):
    b.write("a.rs", UGLY)
    b.write("b.rs", CLEAN)
    code, out, err = b("format", "--check", ".")
    eq((code, out), (1, "./a.rs\n" if not WINDOWS else ".\\a.rs\n"), "check stdout")
    assert re.search(r"^Checked 2 files in (?:\S+ ms|<0\.1 ms|\S+ s) \(1 needs formatting\)$", err.strip()), err

    code, out, err = b("format", ".")
    eq((code, out), (0, ""), "format stdout")
    assert re.search(r"^Formatted 1 file \(1 unchanged\) in (?:\S+ ms|<0\.1 ms|\S+ s)$", err.strip()), err

    code, out, err = b("format", ".")
    eq((code, out), (0, ""), "second format stdout")
    assert re.search(r"^2 files unchanged in (?:\S+ ms|<0\.1 ms|\S+ s)$", err.strip()), err

    code, out, err = b("format", "--check", ".")
    eq((code, out), (0, ""), "clean check stdout")
    assert re.search(r"^Checked 2 files in (?:\S+ ms|<0\.1 ms|\S+ s)$", err.strip()), err

    eq(b("format", "-q", ".")[::2], (0, ""), "arf format -q")
    eq(b("format", "--quiet", "--check", ".")[::2], (0, ""), "arf format --quiet --check")
    eq(b("format", "-", stdin=UGLY), (0, CLEAN, ""), "stdin stays quiet on stderr")


def test_file_is_rewritten_in_place(b):
    f = b.write("main.rs", UGLY)
    code, out, _ = b("format", "main.rs")
    eq((code, out, f.read_text()), (0, "", CLEAN), "exit code, stdout and file")


def test_formatted_file_is_not_touched(b):
    f = b.write("main.rs", CLEAN)
    os.utime(f, (1_000_000_000, 1_000_000_000))
    eq(b("format", "main.rs")[0], 0, "exit code")
    eq(f.stat().st_mtime, 1_000_000_000, "mtime")


def test_permissions_are_kept(b):
    if WINDOWS:
        return
    f = b.write("main.rs", UGLY)
    f.chmod(0o755)
    b("format", "main.rs")
    eq((f.read_text(), oct(f.stat().st_mode & 0o777)), (CLEAN, "0o755"), "contents and mode")


def test_no_stray_files(b):
    b.write("main.rs", UGLY)
    b("format", "main.rs")
    eq(sorted(os.listdir(b.root)), ["main.rs"], "directory listing")


def test_directory_is_recursive(b):
    a, c = b.write("src/a.rs", UGLY), b.write("src/x/c.rs", UGLY)
    skipped = [b.write("src/target/t.rs", UGLY), b.write("src/.hidden/h.rs", UGLY), b.write("src/n.txt", UGLY)]
    eq(b("format", "src")[0], 0, "exit code")
    eq([f.read_text() for f in (a, c)], [CLEAN] * 2, "the files")
    eq([f.read_text() for f in skipped], [UGLY] * 3, "target, hidden directories and other extensions")


def test_mod_is_not_followed(b):
    b.write("main.rs", "mod  a;\n")
    a = b.write("a.rs", UGLY)
    eq(b("format", "main.rs")[0], 0, "exit code")
    eq(a.read_text(), UGLY, "a file that was not given")


def test_missing_mod_is_fine(b):
    f = b.write("main.rs", "mod  nowhere;\n")
    eq((b("format", "main.rs")[0], f.read_text()), (0, "mod nowhere;\n"), "exit code and contents")


def test_stdin_to_stdout(b):
    eq(b("format", "-", stdin=UGLY)[:2], (0, CLEAN), "exit code and stdout")


def test_check_clean(b):
    b.write("main.rs", CLEAN)
    eq(b("format", "--check", "main.rs")[:2], (0, ""), "exit code and stdout")


def test_check_dirty(b):
    f = b.write("bad.rs", UGLY)
    b.write("good.rs", CLEAN)
    eq(b("format", "--check", "bad.rs", "good.rs")[:2], (1, "bad.rs\n"), "exit code and stdout")
    eq(f.read_text(), UGLY, "file")


def test_check_stdin(b):
    eq(b("format", "--check", "-", stdin=UGLY)[:2], (1, ""), "unformatted")
    eq(b("format", "--check", "-", stdin=CLEAN)[:2], (0, ""), "formatted")


def test_syntax_error_keeps_file(b):
    f = b.write("main.rs", BROKEN)
    code, out, err = b("format", "main.rs")
    eq((code, out, f.read_text()), (2, "", BROKEN), "exit code, stdout and file")
    assert re.search(r"^main\.rs:\d+:\d+: ", err, re.M), f"no position on stderr: {err!r}"


def test_syntax_error_stdin(b):
    code, out, err = b("format", "-", stdin=BROKEN)
    eq((code, out), (2, ""), "exit code and stdout")
    assert re.search(r"^<stdin>:\d+:\d+: ", err, re.M), f"no position on stderr: {err!r}"


def test_error_does_not_stop_others(b):
    b.write("a.rs", BROKEN)
    z = b.write("z.rs", UGLY)
    eq((b("format", "a.rs", "z.rs")[0], z.read_text()), (2, CLEAN), "exit code and the other file")


def test_error_wins_over_check(b):
    b.write("a.rs", BROKEN)
    b.write("z.rs", UGLY)
    eq(b("format", "--check", "a.rs", "z.rs")[:2], (2, "z.rs\n"), "exit code and stdout")


def test_missing_file(b):
    code, _, err = b("format", "none.rs")
    eq(code, 2, "exit code")
    assert "none.rs" in err, f"no path on stderr: {err!r}"


def test_invalid_utf8(b):
    f = b.write("main.rs", b"fn  main() { \"\xff\"; }\n")
    eq((b("format", "main.rs")[0], f.read_bytes()), (2, b"fn  main() { \"\xff\"; }\n"), "exit code and file")


def test_usage_errors(b):
    b.write("main.rs", UGLY)
    for args in (["format"], ["format", "--nope", "main.rs"], ["format", "--config", "nope=1", "main.rs"], []):
        eq(b(*args)[0], 2, f"arf {' '.join(args)} : exit code")


LONG = "fn main() {\n    foo(aaaaaaaaaa, bbbbbbbbbb, cccccccccc);\n}\n"


def test_config_flag(b):
    src = "fn main() {\n    if a {\n        b();\n    }\n}\n"
    eq(b("format", "--config", "tab_spaces=2,max_width=80", "-", stdin=src)[:2],
       (0, "fn main() {\n  if a {\n    b();\n  }\n}\n"), "tab_spaces=2")
    eq(b("format", "--config", "hard_tabs=true", "-", stdin=src)[:2],
       (0, "fn main() {\n\tif a {\n\t\tb();\n\t}\n}\n"), "hard_tabs=true")


def test_max_width(b):
    eq(b("format", "-", stdin=LONG)[1], LONG, "default (100)")
    _, out, _ = b("format", "--config", "max_width=30", "-", stdin=LONG)
    assert max(map(len, out.splitlines())) <= 30, f"wider than 30 columns:\n{out}"


def test_rustfmt_toml(b):
    src = "fn main() {\n    a();\n}\n"
    b.write("rustfmt.toml", 'tab_spaces = 2\nwrap_comments = true\n')
    f = b.write("src/deep/main.rs", src)
    code, _, err = b("format", "src/deep/main.rs")
    eq((code, f.read_text()), (0, "fn main() {\n  a();\n}\n"), "rustfmt.toml in a parent directory")
    assert "wrap_comments" in err, f"no warning about the unsupported key: {err!r}"
    b("format", "--config", "tab_spaces=3", "src/deep/main.rs")
    eq(f.read_text(), "fn main() {\n   a();\n}\n", "the command line wins")


def test_ignore(b):
    b.write("rustfmt.toml", 'ignore = [\n    "/vendor", # external\n    "*_gen.rs",\n]\n')
    names = ["vendor/a.rs", "src/x_gen.rs", "src/vendor/a.rs", "src/b.rs"]
    files = [b.write(n, UGLY) for n in names]
    code, _, err = b("format", ".")
    eq(code, 0, "exit code")
    assert "warning:" not in err, f"unexpected warning: {err!r}"
    eq(b("format", "-q", ".")[::2], (0, ""), "quiet exit code and stderr")
    eq(b("format", "vendor/a.rs")[0], 0, "given directly")
    eq([f.read_text() for f in files], [UGLY, UGLY, CLEAN, CLEAN], "ignored files and the others")


def test_cargo_edition(b):
    src = "fn main() {\n    let async = 1;\n}\n"
    f = b.write("old/src/main.rs", src)
    b.write("Cargo.toml", '[workspace]\n[workspace.package]\nedition = "2015"\n')
    for text in ('edition = "2015"', "edition.workspace = true", "edition = { workspace = true }", ""):
        b.write("old/Cargo.toml", f'[package]\nname = "old"\n{text}\n')
        eq(b("format", "--check", "old")[0], 0, f"Cargo.toml with {text!r}")
    eq(b("format", "--edition", "2024", "old")[0], 2, "the command line wins")
    b.write("old/Cargo.toml", '[package]\nedition = "2024"\n')
    eq((b("format", "old")[0], f.read_text()), (2, src), "a syntax error in 2024")


def config_case(b, config, src, expected):
    eq(b("format", "--config", config, "-", stdin=src)[:2], (0, expected), config)
    eq(b("format", "--config", config, "-", stdin=expected)[:2], (0, expected), f"{config}  (idempotence)")


USES = """\
// license
use foo::z;
use std::a::b;

use crate::x::{self, y};
// about q
use foo::q;
use std::a::b::c;
use foo; // trailing
pub use foo::k;
#[cfg(x)]
use foo::j;
"""


def test_group_imports(b):
    config_case(b, "group_imports=StdExternalCrate", USES, """\
// license
use std::a::b;
use std::a::b::c;

use foo; // trailing
#[cfg(x)]
use foo::j;
pub use foo::k;
// about q
use foo::q;
use foo::z;

use crate::x::{self, y};
""")
    config_case(b, "group_imports=One", "use b::x;\n\nuse std::a;\n\nuse crate::c;\n",
                "use crate::c;\nuse b::x;\nuse std::a;\n")
    # Does not cross a heading comment
    src = "use std::a;\n\n// heading\n\nuse alloc::b;\n"
    config_case(b, "group_imports=StdExternalCrate", src, src)


def test_imports_granularity(b):
    src = "use a::b;\nuse a::b::{c, d::e};\nuse a::{f as g, h::{self}};\npub use a::i;\nuse j;\nuse j::k;\n"
    for unit, expected in {
        "Crate": "pub use a::i;\nuse a::{\n    b,\n    b::{c, d::e},\n    f as g,\n    h::{self},\n};\nuse j;\nuse j::k;\n",
        "Module": "use a::b::c;\nuse a::b::d::e;\nuse a::h::{self};\npub use a::i;\nuse a::{b, f as g};\nuse j;\nuse j::k;\n",
        "Item": "use a::b;\nuse a::b::c;\nuse a::b::d::e;\nuse a::f as g;\nuse a::h::{self};\npub use a::i;\nuse j;\nuse j::k;\n",
    }.items():
        config_case(b, f"imports_granularity={unit}", src, expected)
    config_case(b, "imports_granularity=One", "use a::b;\nuse c;\nuse a::d;\n", "use {\n    a::{b, d},\n    c,\n};\n")
    # Does not merge items with attributes or comments
    src = "use a::b;\n#[cfg(x)]\nuse a::c;\nuse a::d; // d\n\n#[rustfmt::skip]\nuse a::{e};\n"
    config_case(b, "imports_granularity=Crate", src, src)


def test_use_field_init_shorthand(b):
    src = "fn f() {\n    let x = S { a: a, b: c, d: /* d */ d };\n    let S { a: a } = x;\n    m!(S { a: a });\n}\n"
    config_case(b, "use_field_init_shorthand=true,use_small_heuristics=Max", src, src.replace("S { a: a, b", "S { a, b"))


def test_format_code_in_doc_comments(b):
    config_case(b, "format_code_in_doc_comments=true", """\
/// ```
/// # fn hidden( ) {
/// let x=1;
///
/// let s="a
///   b";
/// # }
/// ```
///
/// - ```no_run
///   if a { b( ); }
///   ```
///
/// ```text
/// let x=1;
/// ```
/// ```
/// let broken=;
/// ```
fn f() {}
""", """\
/// ```
/// # fn hidden( ) {
/// let x = 1;
///
/// let s = "a
///   b";
/// # }
/// ```
///
/// - ```no_run
///   if a { b( ); }
///   ```
///
/// ```text
/// let x=1;
/// ```
/// ```
/// let broken=;
/// ```
fn f() {}
""")


def test_newline_style(b):
    for style, src, expected in (("Unix", b"fn a() {}\r\n", b"fn a() {}\n"), ("Windows", b"fn a() {}\n", b"fn a() {}\r\n")):
        f = b.write("main.rs", src)
        b("format", "--config", f"newline_style={style}", "main.rs")
        eq(f.read_bytes(), expected, style)


def test_edition(b):
    src = "fn main() {\n    let async = 1;\n}\n"
    eq(b("format", "--edition", "2015", "-", stdin=src)[:2], (0, src), "async is an identifier in 2015")
    eq(b("format", "-", stdin=src)[0], 2, "default (2024): a syntax error")


def test_style_edition(b):
    src = "use a::{x10, x8};\n"
    eq(b("format", "--edition", "2021", "-", stdin=src)[1], "use a::{x10, x8};\n", "follows the edition (2021)")
    eq(b("format", "--edition", "2021", "--style-edition", "2024", "-", stdin=src)[1],
       "use a::{x8, x10};\n", "style edition 2024")


def test_crlf_is_kept(b):
    src = b"fn  main() {\r\n// a\r\n}\r\n"
    f = b.write("main.rs", src)
    b("format", "main.rs")
    eq(f.read_bytes(), b"fn main() {\r\n    // a\r\n}\r\n", "line endings")


def test_edges(b):
    eq(b("format", "-", stdin="")[:2], (0, "\n"), "empty input (as in rustfmt)")
    eq(b("format", "-", stdin="fn main() {}")[:2], (0, "fn main() {}\n"), "final newline")
    eq(b("format", "-", stdin=b"\xef\xbb\xbffn  main() {}\n")[:2], (0, "fn main() {}\n"), "BOM")


def test_help(b):
    code, out, err = b()
    eq((code, out), (2, ""), "without arguments")
    assert "usage: arf <command>" in err, err
    for args, expected in {
        ("help",): "usage: arf <command>",
        ("--help",): "usage: arf <command>",
        ("help", "format"): "usage: arf format",
        ("format", "--help"): "usage: arf format",
        ("help", "migrate"): "usage: arf migrate",
        ("migrate", "--help"): "usage: arf migrate",
        ("--version",): "arf ",
    }.items():
        code, out, err = b(*args)
        eq((code, err), (0, ""), f"arf {' '.join(args)}")
        assert expected in out, out
    code, out, _ = b.cargo("--help")
    assert code == 0 and "usage: cargo arf" in out, out
    eq([b(*a)[0] for a in (["nope"], ["help", "nope"], ["migrate", "--nope"])], [2, 2, 2], "unknown commands")
    eq([b.cargo(*a)[0] for a in (["--nope"], ["x.rs"], ["-p"])], [2, 2, 2], "wrong arguments of cargo arf")


def test_stdin_filepath(b):
    b.write("rustfmt.toml", "tab_spaces = 2\n")
    b.write("old/Cargo.toml", '[package]\nname = "old"\nedition = "2015"\n')
    b.write("old/rustfmt.toml", 'tab_spaces = 3\nignore = ["gen.rs"]\n')
    src = "fn  main() {\nlet async = 1;\n}\n"
    path = b.root / "old" / "x.rs"
    for args in (["--stdin-filepath", "old/x.rs", "-"], [f"--stdin-filepath={path}"], ["--stdin-filepath", "old/new/x.rs"]):
        eq(b("format", *args, stdin=src)[:2], (0, "fn main() {\n   let async = 1;\n}\n"), " ".join(args))
    eq(b("format", "--stdin-filepath", "old/gen.rs", stdin=src)[:2], (0, src), "an ignored file")
    eq(b("format", "--check", "--stdin-filepath", "old/gen.rs", stdin=src)[0], 0, "--check with an ignored file")
    code, _, err = b("format", "--stdin-filepath", "x.rs", stdin=src)
    assert code == 2 and err.startswith("x.rs:2:5: "), err
    eq(b("format", "--stdin-filepath", "old/x.rs", "y.rs")[0], 2, "with another path")


def package(b, name, files=(), extra="", edition="2021"):
    b.write(f"{name}/Cargo.toml", f'[package]\nname = "{Path(name).name}"\nversion = "0.0.0"\nedition = "{edition}"\n{extra}')
    for f, text in dict(files).items():
        b.write(f"{name}/{f}", text)


def test_cargo_follows_modules(b):
    package(b, "p", {
        "build.rs": UGLY,
        "examples/e.rs": UGLY,
        "tests/t.rs": "mod  common;\n",
        "tests/fixtures/broken.rs": BROKEN,
        "src/unused.rs": BROKEN,
        "src/lib.rs": """mod  a;
/* mod unused; */ mod r#type;
#[cfg(nope)] mod missing;
#[path = "other/b.rs"] mod renamed;
#[cfg_attr(windows, path = "win.rs")] mod sys;
#[rustfmt::skip] mod skipped;
mod skipped_inside;
mod inline { mod c; #[path = "d.rs"] mod e; mod deep { mod f; } }
#[path = "elsewhere"] mod moved { mod g; }
cfg_if::cfg_if! { if #[cfg(x)] { mod h; } else { mod i; } }
fn f() { mod unused; }
other! { mod unused; }
""",
        "src/a.rs": "mod  a1; mod a2; mod nested { mod a3; }\n",
        "src/skipped.rs": UGLY,
        "src/skipped_inside.rs": "#![rustfmt::skip]\nmod  unused;\n",
        "src/other/b.rs": "mod  b1;\n",
        **{f"src/{n}.rs": UGLY for n in (
            "a/a1", "a/a2/mod", "a/nested/a3", "type", "other/b1", "sys", "win", "inline/c", "inline/d",
            "inline/deep/f", "elsewhere/g", "h", "i")},
        "tests/common/mod.rs": "mod  x;\n",
        "tests/common/x.rs": UGLY,
    })
    expected = sorted(["build.rs", "examples/e.rs", "tests/t.rs", "tests/common/mod.rs", "tests/common/x.rs"] + [
        f"src/{n}.rs" for n in (
            "lib", "a", "a/a1", "a/a2/mod", "a/nested/a3", "type", "other/b", "other/b1", "sys", "win", "inline/c",
            "inline/d", "inline/deep/f", "elsewhere/g", "h", "i")])
    eq(b.unformatted(cwd="p"), expected, "the files")
    if not WINDOWS and b("fmt", "--version", cwd="p", program=["cargo"])[0] == 0:
        # rustfmt gives up at a missing module
        lib = b.root / "p/src/lib.rs"
        lib.write_text(lib.read_text().replace("#[cfg(nope)] mod missing;\n", ""))
        out = b("fmt", "--", "--check", "-l", cwd="p", program=["cargo"])[1]
        eq(sorted(os.path.relpath(f, b.root / "p") for f in out.splitlines()), expected, "the files of cargo fmt")
    code, out, err = b.cargo(cwd="p")
    eq((code, out), (0, ""), "formatting")
    assert re.search(r"^Formatted 21 files \(1 unchanged\) in ", err.strip()), err
    eq(b.cargo("-q", cwd="p"), (0, "", ""), "quiet formatting")
    eq(b.unformatted(cwd="p"), [], "afterwards")
    eq((b.root / "p/tests/fixtures/broken.rs").read_text(), BROKEN, "a fixture")


def test_cargo_selects_packages(b):
    lib = {"src/lib.rs": UGLY}
    b.write("ws/Cargo.toml", '[workspace]\nmembers = ["a", "b", "c"]\nresolver = "2"\n')
    package(b, "ws/a", lib, '[dependencies]\nout = { path = "../../out" }\n')
    package(b, "ws/b", lib)
    package(b, "ws/c", lib)
    package(b, "out", lib)
    every = ["a/src/lib.rs", "b/src/lib.rs", "c/src/lib.rs"]
    eq(b.unformatted(cwd="ws"), every, "in the root")
    eq(b.unformatted(cwd="ws/a"), ["src/lib.rs"], "in a package")
    eq(b.unformatted(cwd="ws/a/src"), ["lib.rs"], "below a package")
    eq(b.unformatted("-p", "a", "c", cwd="ws"), [every[0], every[2]], "-p a c")
    eq(b.unformatted("-p", "a", "--package=b", cwd="ws"), every[:2], "-p a --package=b")
    eq(b.unformatted("--manifest-path", "ws/b/Cargo.toml"), ["ws/b/src/lib.rs"], "--manifest-path")
    eq(len(b.unformatted("--all", cwd="ws/b")), 4, "--all, with a local dependency outside")
    eq(b.unformatted("--", "--check", cwd="ws"), every, "options after --")
    eq(b.cargo("-p", "nope", cwd="ws")[0], 2, "an unknown package")
    eq(b.cargo("--manifest-path", "ws/Cargo.toml")[0], 2, "a workspace without a root package")
    eq(b.cargo()[0], 2, "outside a package")


def test_cargo_edition_and_config(b):
    # `common` is outside the package, so only the target knows the edition
    b.write("common/x.rs", "fn  f() {\n    let async = 1;\n}\n")
    package(b, "p", {"src/lib.rs": '#[path = "../../common/x.rs"]\nmod x;\n'}, edition="2015")
    code, _, err = b.cargo("-v", cwd="p")
    assert code == 0 and err.count("formatting ") == 2, err
    b.write("rustfmt.toml", "tab_spaces = 2\n")
    b.cargo(cwd="p")
    eq((b.root / "common/x.rs").read_text(), "fn f() {\n  let async = 1;\n}\n", "rustfmt.toml")
    b.cargo("--", "--config", "tab_spaces=3", cwd="p")
    eq((b.root / "common/x.rs").read_text(), "fn f() {\n   let async = 1;\n}\n", "--config")
    eq(b.cargo("--edition", "2024", cwd="p")[0], 2, "--edition")


def migrate(b, files):
    """Runs `arf migrate --write` on the files. Returns their new contents and the output."""
    subprocess.run(["git", "init", "-q"], cwd=b.root, check=True)
    package(b, ".", {"src/lib.rs": CLEAN, "Cargo.toml": '[package]\nname = "p"\nedition = "2021"\n'})
    for name, text in files.items():
        b.write(name, text)
    code, dry, err = b("migrate")
    eq((code, err), (0, ""), "exit code and stderr")
    eq({n: (b.root / n).read_bytes() for n in files}, {n: t.encode() for n, t in files.items()}, "without --write")
    code, out, err = b("migrate", "--write")
    eq((code, err), (0, ""), "exit code and stderr with --write")
    eq(out.split("\nNext:")[0], dry.split("\nNext:")[0], "the output with and without --write")
    new = {n: (b.root / n).read_bytes().decode() for n in files}
    b("migrate", "--write")
    eq({n: (b.root / n).read_bytes().decode() for n in files}, new, "migrating twice")
    return new, out.replace("\\", "/")


def install_step(pad, eol="\n"):
    v = version()
    return (f"{pad}- name: Install arf{eol}{pad}  run: curl -fsSL https://github.com/nahco314/arf/releases/"
            f"download/v{v}/install.sh | ARF_VERSION={v} sh{eol}")


def version():
    return re.search(r'^version = "(.*)"', (Path(__file__).parents[2] / "Cargo.toml").read_text(), re.M)[1]


def test_migrate_workflow(b):
    name = ".github/workflows/ci.yml"
    old = """on: push
jobs:
  fmt:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v5
      # Style
      - name: Format   # keep this
        run: cargo +nightly fmt --all -- --check # and this
      - run: |
          if ! rustfmt --check --edition 2021 $(git ls-files '*.rs') >/dev/null 2>&1; then
            echo "run cargo fmt"
          fi
  windows:
    runs-on: windows-latest
    steps:
      - run: cargo fmt --check
  other:
    runs-on: ubuntu-latest
    steps:
      - run: cargo fmt -- --emit stdout
      - run: rustfmt src/lib.rs
      - run: "cargo fmt --check"
"""
    new, out = migrate(b, {name: old})
    expected = (old.replace("      # Style\n", install_step("      ") + "      # Style\n")
                .replace("cargo +nightly fmt --all", "cargo arf --all")
                .replace("rustfmt --check --edition", "arf format --check --edition")
                .replace('      - run: "cargo fmt --check"', install_step("      ") + '      - run: "cargo arf --check"'))
    eq(new[name], expected, name)
    by_hand = out.split("To change by hand:")[1].split("\n\n")[0]
    eq(re.findall(r"ci\.yml:(\d+)", by_hand), ["17", "21", "22"], "to change by hand")
    assert f"{name}:12\n" in out, out
    crlf = old.replace("\n", "\r\n")
    eq(migrate(b, {name: crlf})[0][name], expected.replace("\n", "\r\n"), "CRLF")


def test_migrate_scripts(b):
    old = {
        "Makefile": "fmt:\n\t@$(CARGO) fmt --all\n\nlint: ; cargo fmt\n",
        "justfile": "fmt *ARGS:\n  cargo fmt\n  cargo fmt {{ARGS}}\n",
        "hooks/pre-commit": "#!/usr/bin/env bash\n# cargo fmt\nset -e; cargo fmt -- --check && echo ok\n"
                            "git diff --name-only | xargs rustfmt +nightly --check\n"
                            "find . -name '*.rs' -exec rustfmt {} +\ncargo fmtx; command -v rustfmt\n",
        ".pre-commit-config.yaml": "repos:\n  - repo: local\n    hooks:\n"
                                   "      - id: a\n        entry: cargo fmt --all -- --check\n        pass_filenames: false\n"
                                   "      - id: b\n        entry: rustfmt --check\n        types: [rust]\n"
                                   "      - id: c\n        entry: cargo fmt --\n",
        ".cargo/config.toml": '[alias]\nf = "fmt --all" # c\ng = ["fmt", "--check"]\nh = "run fmt"\n[x]\nf = "fmt"\n',
        "README.md": "Run `cargo fmt`.\n",
        "src/skip.rs": "#[rustfmt::skip]\nfn main() {}\n",
        "rustfmt.toml": "max_width = 90\nwrap_comments = true\nformat_strings = false\n",
    }
    new, out = migrate(b, old)
    eq(new, {
        **old,
        "Makefile": old["Makefile"].replace("$(CARGO) fmt", "$(CARGO) arf"),
        "justfile": old["justfile"].replace("cargo fmt\n", "cargo arf\n"),
        "hooks/pre-commit": old["hooks/pre-commit"].replace("e; cargo fmt", "e; cargo arf")
        .replace("rustfmt +nightly --check", "arf format --check").replace("rustfmt {}", "arf format {}"),
        ".pre-commit-config.yaml": old[".pre-commit-config.yaml"].replace("cargo fmt --all", "cargo arf --all")
        .replace("rustfmt --check", "arf format --check"),
        ".cargo/config.toml": old[".cargo/config.toml"].replace('"fmt --all"', '"arf --all"').replace('["fmt"', '["arf"'),
    }, "the files")
    for part in ("Makefile:4\n", "justfile:3: cannot", "hooks/pre-commit:2,6\n", ".pre-commit-config.yaml:11: `cargo arf`",
                 "README.md:1\n", "option `wrap_comments` is ignored", "arf would change 0 of 1 files, about 0 of 3 lines"):
        assert part in out, f"{part!r} is not in:\n{out}"
    assert "skip.rs" not in out and "format_strings" not in out, out


def test_migrate_vscode(b):
    key, value = '"rust-analyzer.rustfmt.overrideCommand"', '["arf", "format", "-"]'
    name = ".vscode/settings.json"
    for old, expected in {
        '{\n    // c\n    "a": 1, // d\n}\n': f'{{\n    {key}: {value},\n    // c\n    "a": 1, // d\n}}\n',
        '{\r\n\t"a": {}\r\n}': f'{{\r\n\t{key}: {value},\r\n\t"a": {{}}\r\n}}',
        "{}\n": f"{{\n  {key}: {value}\n}}\n",
        "{\n}\n": f"{{\n  {key}: {value}\n}}\n",
        '{ "a": 1 }': f'{{ {key}: {value}, "a": 1 }}',
        f'{{\n  {key}: [\n    "rustfmt", // x\n    "--edition=2021",\n  ], // y\n}}': f"{{\n  {key}: {value}, // y\n}}",
        f'{{ {key}: ["leptosfmt", "--stdin"] }}': None,
        "{ broken": None,
    }.items():
        new, out = migrate(b, {name: old})
        eq(new[name], old if expected is None else expected, f"{old!r}")
        eq("To change by hand" in out, expected is None, f"{old!r} by hand")
        if expected:
            json.loads(re.sub(r"//.*|,(?=\s*(//.*\s*)*\})", "", new[name]))


class Quiet(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass


def release(b, archive):
    """Serves the tested binaries like the releases page of GitHub, and returns the URL and the archive."""
    exe = Path(b.arf[0]).suffix
    for d in ("latest/download", "download/v1.2.3"):
        path = b.write(f"site/{d}/{archive}", "")
        names = [(b.arf[0], f"arf{exe}"), (b.cargo_arf, f"cargo-arf{exe}")]
        if archive.endswith(".zip"):
            with zipfile.ZipFile(path, "w") as z:
                for source, name in names:
                    z.write(source, name)
        else:
            with tarfile.open(path, "w:gz") as t:
                for source, name in names:
                    t.add(source, name)
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        b.write(f"site/{d}/SHA256SUMS", f"{'0' * 64}  arf-other.tar.gz\n{digest}  {archive}\n")
    handler = functools.partial(Quiet, directory=str(b.root / "site"))
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{server.server_port}", path


def check_installer(b, program, archive):
    base, path = release(b, archive)
    exe = Path(b.arf[0]).suffix
    home = b.root / "home"
    home.mkdir()

    def install(**env):
        env = {"CARGO_HOME": str(home / "cargo"), "ARF_VERSION": "", "ARF_INSTALL_DIR": "", **env}
        return b(program=program, ARF_DOWNLOAD_BASE=base, HOME=str(home), USERPROFILE=str(home), **env)

    def installed(d):
        eq(sorted(os.listdir(home / d)), [f"arf{exe}", f"cargo-arf{exe}"], d)
        eq(b("--version", program=[str(home / d / f"arf{exe}")])[0], 0, f"arf in {d}")

    code, out, err = install()
    eq((code, err), (0, ""), "exit code and stderr")
    assert "not on your PATH" in out and version() in out, out
    installed(".local/bin")
    (home / "cargo/bin").mkdir(parents=True)
    code, out, _ = install(PATH=os.pathsep.join([str(home / "cargo/bin"), os.environ["PATH"]]))
    assert code == 0 and "PATH" not in out, out
    installed("cargo/bin")
    eq(install(ARF_VERSION="1.2.3", ARF_INSTALL_DIR=str(home / "x y"))[0], 0, "with a version and a directory")
    installed("x y")
    eq(install(ARF_INSTALL_DIR=str(home / "x y"))[0], 0, "over an old version")
    installed("x y")
    code, _, err = install(ARF_VERSION="9.9.9", ARF_INSTALL_DIR=str(home / "none"))
    assert code and not (home / "none").exists(), "an unknown version"
    path.write_bytes(path.read_bytes() + b"x")
    code, _, err = install(ARF_VERSION="v1.2.3", ARF_INSTALL_DIR=str(home / "none"))
    assert code and "checksum" in err and not (home / "none").exists(), f"a wrong checksum: {err}"


ROOT = Path(__file__).resolve().parents[2]


def test_install_sh(b):
    if WINDOWS:
        return
    arch = {"arm64": "aarch64", "amd64": "x86_64"}.get(platform.machine(), platform.machine())
    system = "apple-darwin" if platform.system() == "Darwin" else "unknown-linux-musl"
    check_installer(b, ["sh", str(ROOT / "install.sh")], f"arf-{arch}-{system}.tar.gz")


def test_install_ps1(b):
    if not WINDOWS:
        return
    arch = {"ARM64": "aarch64", "AMD64": "x86_64"}[platform.machine()]
    # As with `irm | iex`
    run = f"Get-Content -Raw '{ROOT / 'install.ps1'}' | Invoke-Expression"
    check_installer(b, ["powershell", "-NoProfile", "-Command", run], f"arf-{arch}-pc-windows-msvc.zip")


def run(arf, pattern):
    for name, fn in sorted(globals().items()):
        if not name.startswith("test_") or pattern not in f"cli/{name}":
            continue
        with tempfile.TemporaryDirectory(prefix="arf-") as d:
            try:
                fn(Box(arf, Path(d).resolve()))
                yield name, None
            except AssertionError as e:
                yield name, str(e)
            except Exception:
                yield name, traceback.format_exc(limit=2)
