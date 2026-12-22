"""docs/testing.md の「CLI の契約」を 1 項目ずつ確かめる。"""
import os
import re
import subprocess
import tempfile
import traceback
from pathlib import Path

UGLY = "fn  main( ) {let x=1;}\n"
CLEAN = "fn main() {\n    let x = 1;\n}\n"
BROKEN = "fn ok() {}\n\nfn main( {\n"


class Box:
    """一時ディレクトリと、そこで動く arf。"""

    def __init__(self, arf, root):
        self.arf, self.root = arf, root

    def write(self, name, text):
        p = self.root / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(text if isinstance(text, bytes) else text.encode())
        return p

    def __call__(self, *args, stdin=""):
        p = subprocess.run([*self.arf, *map(str, args)], cwd=self.root, capture_output=True, timeout=10,
                           input=stdin if isinstance(stdin, bytes) else stdin.encode())
        return p.returncode, p.stdout.decode(errors="replace"), p.stderr.decode(errors="replace")


def eq(actual, expected, what):
    assert actual == expected, f"{what}: 期待 {expected!r}、実際 {actual!r}"


def test_file_is_rewritten_in_place(b):
    f = b.write("main.rs", UGLY)
    code, out, _ = b("format", "main.rs")
    eq((code, out, f.read_text()), (0, "", CLEAN), "終了コード、標準出力、ファイル")


def test_formatted_file_is_not_touched(b):
    f = b.write("main.rs", CLEAN)
    os.utime(f, (1_000_000_000, 1_000_000_000))
    eq(b("format", "main.rs")[0], 0, "終了コード")
    eq(f.stat().st_mtime, 1_000_000_000, "mtime")


def test_permissions_are_kept(b):
    f = b.write("main.rs", UGLY)
    f.chmod(0o755)
    b("format", "main.rs")
    eq((f.read_text(), oct(f.stat().st_mode & 0o777)), (CLEAN, "0o755"), "内容と権限")


def test_no_stray_files(b):
    b.write("main.rs", UGLY)
    b("format", "main.rs")
    eq(sorted(os.listdir(b.root)), ["main.rs"], "ディレクトリの中身")


def test_directory_is_recursive(b):
    a, c = b.write("src/a.rs", UGLY), b.write("src/x/c.rs", UGLY)
    skipped = [b.write("src/target/t.rs", UGLY), b.write("src/.hidden/h.rs", UGLY), b.write("src/n.txt", UGLY)]
    eq(b("format", "src")[0], 0, "終了コード")
    eq([f.read_text() for f in (a, c)], [CLEAN] * 2, "対象のファイル")
    eq([f.read_text() for f in skipped], [UGLY] * 3, "target、隠しディレクトリ、.rs 以外")


def test_mod_is_not_followed(b):
    b.write("main.rs", "mod  a;\n")
    a = b.write("a.rs", UGLY)
    eq(b("format", "main.rs")[0], 0, "終了コード")
    eq(a.read_text(), UGLY, "指定していないファイル")


def test_missing_mod_is_fine(b):
    f = b.write("main.rs", "mod  nowhere;\n")
    eq((b("format", "main.rs")[0], f.read_text()), (0, "mod nowhere;\n"), "終了コードと内容")


def test_stdin_to_stdout(b):
    eq(b("format", "-", stdin=UGLY)[:2], (0, CLEAN), "終了コードと標準出力")


def test_check_clean(b):
    b.write("main.rs", CLEAN)
    eq(b("format", "--check", "main.rs")[:2], (0, ""), "終了コードと標準出力")


def test_check_dirty(b):
    f = b.write("bad.rs", UGLY)
    b.write("good.rs", CLEAN)
    eq(b("format", "--check", "bad.rs", "good.rs")[:2], (1, "bad.rs\n"), "終了コードと標準出力")
    eq(f.read_text(), UGLY, "ファイル")


def test_check_stdin(b):
    eq(b("format", "--check", "-", stdin=UGLY)[:2], (1, ""), "整形が必要なとき")
    eq(b("format", "--check", "-", stdin=CLEAN)[:2], (0, ""), "整形済みのとき")


def test_syntax_error_keeps_file(b):
    f = b.write("main.rs", BROKEN)
    code, out, err = b("format", "main.rs")
    eq((code, out, f.read_text()), (2, "", BROKEN), "終了コード、標準出力、ファイル")
    assert re.search(r"^main\.rs:\d+:\d+: ", err, re.M), f"stderr に位置がありません: {err!r}"


def test_syntax_error_stdin(b):
    code, out, err = b("format", "-", stdin=BROKEN)
    eq((code, out), (2, ""), "終了コードと標準出力")
    assert re.search(r"^<stdin>:\d+:\d+: ", err, re.M), f"stderr に位置がありません: {err!r}"


def test_error_does_not_stop_others(b):
    b.write("a.rs", BROKEN)
    z = b.write("z.rs", UGLY)
    eq((b("format", "a.rs", "z.rs")[0], z.read_text()), (2, CLEAN), "終了コードと残りのファイル")


def test_error_wins_over_check(b):
    b.write("a.rs", BROKEN)
    b.write("z.rs", UGLY)
    eq(b("format", "--check", "a.rs", "z.rs")[:2], (2, "z.rs\n"), "終了コードと標準出力")


def test_missing_file(b):
    code, _, err = b("format", "none.rs")
    eq(code, 2, "終了コード")
    assert "none.rs" in err, f"stderr にパスがありません: {err!r}"


def test_invalid_utf8(b):
    f = b.write("main.rs", b"fn  main() { \"\xff\"; }\n")
    eq((b("format", "main.rs")[0], f.read_bytes()), (2, b"fn  main() { \"\xff\"; }\n"), "終了コードとファイル")


def test_usage_errors(b):
    b.write("main.rs", UGLY)
    for args in (["format"], ["format", "--nope", "main.rs"], ["format", "--config", "nope=1", "main.rs"], []):
        eq(b(*args)[0], 2, f"arf {' '.join(args)} の終了コード")


LONG = "fn main() {\n    foo(aaaaaaaaaa, bbbbbbbbbb, cccccccccc);\n}\n"


def test_config_flag(b):
    src = "fn main() {\n    if a {\n        b();\n    }\n}\n"
    eq(b("format", "--config", "tab_spaces=2,max_width=80", "-", stdin=src)[:2],
       (0, "fn main() {\n  if a {\n    b();\n  }\n}\n"), "tab_spaces=2")
    eq(b("format", "--config", "hard_tabs=true", "-", stdin=src)[:2],
       (0, "fn main() {\n\tif a {\n\t\tb();\n\t}\n}\n"), "hard_tabs=true")


def test_max_width(b):
    eq(b("format", "-", stdin=LONG)[1], LONG, "既定（100）")
    _, out, _ = b("format", "--config", "max_width=30", "-", stdin=LONG)
    assert max(map(len, out.splitlines())) <= 30, f"30 桁に収まっていません:\n{out}"


def test_rustfmt_toml(b):
    src = "fn main() {\n    a();\n}\n"
    b.write("rustfmt.toml", 'tab_spaces = 2\nwrap_comments = true\n')
    f = b.write("src/deep/main.rs", src)
    code, _, err = b("format", "src/deep/main.rs")
    eq((code, f.read_text()), (0, "fn main() {\n  a();\n}\n"), "親ディレクトリの rustfmt.toml")
    assert "wrap_comments" in err, f"未対応のキーの警告がありません: {err!r}"
    b("format", "--config", "tab_spaces=3", "src/deep/main.rs")
    eq(f.read_text(), "fn main() {\n   a();\n}\n", "コマンドラインの優先")


def test_ignore(b):
    b.write("rustfmt.toml", 'ignore = [\n    "/vendor", # 外部\n    "*_gen.rs",\n]\n')
    names = ["vendor/a.rs", "src/x_gen.rs", "src/vendor/a.rs", "src/b.rs"]
    files = [b.write(n, UGLY) for n in names]
    eq(b("format", ".")[::2], (0, ""), "終了コードと stderr")
    eq(b("format", "vendor/a.rs")[0], 0, "直接渡したとき")
    eq([f.read_text() for f in files], [UGLY, UGLY, CLEAN, CLEAN], "除外したものと、それ以外")


def test_cargo_edition(b):
    src = "fn main() {\n    let async = 1;\n}\n"
    f = b.write("old/src/main.rs", src)
    b.write("Cargo.toml", '[workspace]\n[workspace.package]\nedition = "2015"\n')
    for text in ('edition = "2015"', "edition.workspace = true", "edition = { workspace = true }", ""):
        b.write("old/Cargo.toml", f'[package]\nname = "old"\n{text}\n')
        eq(b("format", "--check", "old")[0], 0, f"Cargo.toml に {text!r}")
    eq(b("format", "--edition", "2024", "old")[0], 2, "コマンドラインの優先")
    b.write("old/Cargo.toml", '[package]\nedition = "2024"\n')
    eq((b("format", "old")[0], f.read_text()), (2, src), "2024 では構文エラー")


def config_case(b, config, src, expected):
    eq(b("format", "--config", config, "-", stdin=src)[:2], (0, expected), config)
    eq(b("format", "--config", config, "-", stdin=expected)[:2], (0, expected), f"{config} の冪等性")


USES = """\
// ライセンス
use foo::z;
use std::a::b;

use crate::x::{self, y};
// q の説明
use foo::q;
use std::a::b::c;
use foo; // 行末
pub use foo::k;
#[cfg(x)]
use foo::j;
"""


def test_group_imports(b):
    config_case(b, "group_imports=StdExternalCrate", USES, """\
// ライセンス
use std::a::b;
use std::a::b::c;

use foo; // 行末
#[cfg(x)]
use foo::j;
pub use foo::k;
// q の説明
use foo::q;
use foo::z;

use crate::x::{self, y};
""")
    config_case(b, "group_imports=One", "use b::x;\n\nuse std::a;\n\nuse crate::c;\n",
                "use crate::c;\nuse b::x;\nuse std::a;\n")
    # 見出しのコメントをまたがない
    src = "use std::a;\n\n// 見出し\n\nuse alloc::b;\n"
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
    # 属性やコメントが付いたものはまとめない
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
    eq(b("format", "--edition", "2015", "-", stdin=src)[:2], (0, src), "2015 では async は識別子")
    eq(b("format", "-", stdin=src)[0], 2, "既定（2024）では構文エラー")


def test_style_edition(b):
    src = "use a::{x10, x8};\n"
    eq(b("format", "--edition", "2021", "-", stdin=src)[1], "use a::{x10, x8};\n", "edition に従う（2021）")
    eq(b("format", "--edition", "2021", "--style-edition", "2024", "-", stdin=src)[1],
       "use a::{x8, x10};\n", "style edition 2024")


def test_crlf_is_kept(b):
    src = b"fn  main() {\r\n// a\r\n}\r\n"
    f = b.write("main.rs", src)
    b("format", "main.rs")
    eq(f.read_bytes(), b"fn main() {\r\n    // a\r\n}\r\n", "改行コード")


def test_edges(b):
    eq(b("format", "-", stdin="")[:2], (0, "\n"), "空の入力（rustfmt と同じ）")
    eq(b("format", "-", stdin="fn main() {}")[:2], (0, "fn main() {}\n"), "末尾の改行")
    eq(b("format", "-", stdin=b"\xef\xbb\xbffn  main() {}\n")[:2], (0, "fn main() {}\n"), "BOM")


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
