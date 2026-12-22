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
