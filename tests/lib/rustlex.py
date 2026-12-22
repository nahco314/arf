"""性質テスト用の小さな Rust 字句解析器。

整形前後で「何が書いてあるか」が変わっていないことを、arf の実装とは独立に確かめるために使う。
構文解析はしない。受け付けるのは rustfmt が受け付けるコードだけでよい。
"""
import re
from collections import Counter, namedtuple

# kind: 'comment' | 'str' | 'word' | 'punct'
Token = namedtuple("Token", "kind text start end")

_TOKEN = re.compile(
    r"""
    (?P<line>//[^\n]*)
  | (?P<block>/\*)
  | (?P<raw>(?:b|c)?r(?P<h>\#*)"(?:.|\n)*?"(?P=h))
  | (?P<str>(?:b|c)?"(?:[^"\\]|\\(?:.|\n))*")
  | (?P<chr>b?'(?:[^'\\\n]|\\(?:x[0-9a-fA-F]{2}|u\{[^}]*\}|.))')
  | (?P<life>'(?:r\#)?\w+)
  | (?P<num>\d(?:[eE][+-]?\d|\w)*(?:\.(?=\d)\d(?:[eE][+-]?\d|\w)*)?)
  | (?P<word>(?:r\#)?\w+)
  | (?P<punct><<=|>>=|\.\.\.|\.\.=|::|->|=>|&&|\|\||[-+*/%^&|=!<>]=|\.\.|[^\s\w])
    """,
    re.X,
)
_KIND = {"line": "comment", "raw": "str", "str": "str", "chr": "str",
         "life": "word", "num": "word", "word": "word", "punct": "punct", "h": "str"}
_BLOCK = re.compile(r"/\*|\*/")


def tokenize(src):
    out, pos, n = [], 0, len(src)
    if src.startswith("#!") and not re.match(r"#!\s*\[", src):
        pos = src.find("\n") % (n + 1)
        out.append(Token("comment", src[:pos], 0, pos))
    while True:
        m = _TOKEN.search(src, pos)
        if not m:
            return out
        start, end, group = m.start(), m.end(), m.lastgroup
        if group == "block":
            depth = 1
            while depth:
                b = _BLOCK.search(src, end)
                if not b:
                    raise ValueError("unterminated block comment")
                depth += 1 if b.group() == "/*" else -1
                end = b.end()
            kind = "comment"
        else:
            kind = _KIND[group]
        out.append(Token(kind, src[start:end], start, end))
        pos = end


_OPEN = {"(": ")", "[": "]", "{": "}"}


def matching(toks, i):
    """toks[i] の開き括弧に対応する閉じ括弧の添字。"""
    depth = 0
    for j in range(i, len(toks)):
        if toks[j].kind == "punct":
            if toks[j].text in _OPEN:
                depth += 1
            elif toks[j].text in ")]}":
                depth -= 1
                if depth == 0:
                    return j
    return len(toks) - 1


def protected(toks):
    """空白を変えると正当に出力が変わりうるトークン（マクロの中、属性、skip された項目）の添字集合。"""
    safe, i, n = set(), 0, len(toks)

    def nxt(j):
        while j < n and toks[j].kind == "comment":
            j += 1
        return j

    while i < n:
        t = toks[i]
        if t.text == "#":
            j = nxt(i + 1)
            inner = j < n and toks[j].text == "!"
            if inner:
                j = nxt(j + 1)
            if j < n and toks[j].text == "[":
                end = matching(toks, j)
                words = [x.text for x in toks[j:end] if x.kind == "word"]
                safe.update(range(i, end + 1))
                i = end + 1
                if "rustfmt" in words and "skip" in words or "rustfmt_skip" in words:
                    if inner:
                        return set(range(n))
                    # 次の項目の終わりまで
                    k = i
                    while k < n:
                        x = toks[k].text if toks[k].kind == "punct" else ""
                        if x in _OPEN:
                            e = matching(toks, k)
                            safe.update(range(k, e + 1))
                            k = e + 1
                            if x == "{":
                                break
                            continue
                        if x and x in ")]}":
                            break
                        safe.add(k)
                        k += 1
                        if x in (";", ","):
                            break
                    i = k
                continue
        elif t.text == "!" and i and toks[i - 1].kind == "word":
            j = nxt(i + 1)
            if j < n and toks[j].kind == "word":
                j = nxt(j + 1)
            if j < n and toks[j].text in _OPEN:
                end = matching(toks, j)
                safe.update(range(i, end + 1))
                i = end + 1
                continue
        elif t.text == "macro" and i + 1 < n and toks[i + 1].kind == "word":
            j = i
            while j < n and toks[j].text != "{":
                j = matching(toks, j) + 1 if toks[j].text == "(" else j + 1
            if j < n:
                end = matching(toks, j)
                safe.update(range(i, end + 1))
                i = end + 1
                continue
        i += 1
    return safe


def perturb(src):
    """改行位置とコメントに触れずに、行頭と行内の空白だけを増やす。

    整形器が本当に整形していれば結果は変わらない。変わった場所は、元の文字列をそのまま
    出力した（整形を諦めた）場所である。
    """
    toks = tokenize(src)
    safe = protected(toks)
    out, pos = [], 0
    for i in range(1, len(toks)):
        a, b = toks[i - 1], toks[i]
        if a.end == b.start or a.kind == "comment" or b.kind == "comment" or i in safe:
            continue
        out.append(src[pos:b.start])
        out.append(" ")
        pos = b.start
    out.append(src[pos:])
    return "".join(out)


def squash(src):
    """コメントと空行に接していない改行を取り除き、手で整形していないコードに近づける。"""
    toks = tokenize(src)
    safe = protected(toks)
    out, pos = [], 0
    for i in range(1, len(toks)):
        a, b = toks[i - 1], toks[i]
        gap = src[a.end:b.start]
        if gap.count("\n") != 1 or a.kind == "comment" or b.kind == "comment" or i in safe:
            continue
        if a.text in "{};" or b.text == "}" or b.text == "#":
            continue
        out.append(src[pos:a.end])
        out.append(" ")
        pos = b.start
    out.append(src[pos:])
    return "".join(out)


# rustfmt の規則が足し引きしてよい記号。残りのトークンは順序も含めて保存されなければならない。
_VOLATILE = {",", ";", "{", "}", "(", ")", "|"}


def _comment_words(text):
    """コメントの飾り（//, /*, 行頭の *）と空白を除いた中身。"""
    text = re.sub(r"^\s*(?://[/!]?|/\*[*!]?|\*(?!/))|\*/\s*$", " ", text, flags=re.M)
    return "".join(text.split())


def _drop_empty(code):
    """rustfmt の規則が取り除く、中身のない for<>、<>、where を除き、vec! の括弧を揃える。"""
    out = []
    code = list(code)
    for i in range(len(code) - 2):  # vec!(…) は vec![…] になる
        if code[i].text == "vec" and code[i + 1].text == "!" and code[i + 2].text in "({":
            end = matching(code, i + 2)
            code[i + 2], code[end] = code[i + 2]._replace(text="["), code[end]._replace(text="]")
    for i, t in enumerate(code):
        nxt = code[i + 1].text if i + 1 < len(code) else ""
        if t.text == "where" and nxt in ("{", ";"):
            continue
        if t.text == ">" and out and out[-1].text == "<":
            out.pop()
            if out and out[-1].text == "for":
                out.pop()
            continue
        out.append(t)
    return out


def signature(src):
    """(コード列, 並べ替えや統合のある use/mod/extern crate に現れる語の集合, コメントの多重集合)"""
    toks = tokenize(src)
    comments = Counter(filter(None, (_comment_words(t.text) for t in toks if t.kind == "comment")))
    code = _drop_empty([t for t in toks if t.kind != "comment"])
    seq, movable, i = [], set(), 0
    while i < len(code):
        t = code[i]
        if t.kind == "word" and t.text in ("use", "mod", "extern"):
            j = i
            while j < len(code) and code[j].text not in (";", "(", "=", "!") and \
                    not (code[j].text == "{" and t.text != "use"):
                j += 1
            if j < len(code) and code[j].text == ";":
                if [x.text for x in code[j - 2:j]] != ["{", "}"]:  # use a::{}; は削除される
                    movable.update(x.text for x in code[i:j] if x.text not in _VOLATILE and x.text != "::")
                i = j + 1
                continue
        if t.text == "extern" and i + 1 < len(code) and code[i + 1].text == '"C"':
            seq.append("extern")  # extern fn と extern "C" fn は同じ
            i += 2
            continue
        if t.text == "#" and i + 2 < len(code) and code[i + 1].text == "[" and code[i + 2].text == "derive":
            i += 3  # 連続する derive は統合される
            while code[i].text != "]":
                if code[i].text not in _VOLATILE:
                    seq.append(code[i].text)
                i += 1
            i += 1
            continue
        if t.kind == "str":
            # 文字列の継続行（\ + 改行）の字下げは意味を持たない
            seq.append(re.sub(r"\\\n\s*", "", t.text) if "r" not in t.text[:2] else t.text)
        elif t.text not in _VOLATILE:
            # 記号は 1 文字ずつ、t.0.0 は 0 . 0 に揃える
            split = t.text if t.kind == "punct" else t.text.replace(".", " . ").split() \
                if i and code[i - 1].text == "." else [t.text]
            seq.extend(split)
        i += 1
    return seq, movable, comments


def lost_content(before, after):
    """before から after への整形で失われた・変わった内容の説明。なければ None。"""
    try:
        a, b = signature(before), signature(after)
    except (ValueError, IndexError) as e:
        return f"出力を字句解析できません: {e}"
    if a[2] != b[2]:
        gone, new = list((a[2] - b[2])), list((b[2] - a[2]))
        # 折り返しなどで分割・結合されただけなら許す
        if sorted("".join(a[2].elements())) != sorted("".join(b[2].elements())):
            return f"コメントが変わりました: 消えた={gone[:3]} 増えた={new[:3]}"
    if a[1] != b[1]:
        return f"use/mod/extern crate が変わりました: 消えた={list(a[1]-b[1])[:5]} 増えた={list(b[1]-a[1])[:5]}"
    if a[0] != b[0]:
        k = next((k for k, (x, y) in enumerate(zip(a[0], b[0])) if x != y), min(len(a[0]), len(b[0])))
        return f"トークン列が変わりました: {' '.join(a[0][max(0,k-4):k+5])!r} → {' '.join(b[0][max(0,k-4):k+5])!r}"
    return None


def items(src):
    """最上位の項目ごとに (正規化したトークン列, 元の文字列) を返す。部門間の矛盾検査に使う。"""
    toks = [t for t in tokenize(src)]
    i, start = 0, 0
    while i < len(toks):
        x = toks[i].text if toks[i].kind == "punct" else ""
        end = None
        if x in _OPEN:
            i = matching(toks, i)
            if x == "{" and not (i + 1 < len(toks) and toks[i + 1].text == ";"):
                end = i
        elif x == ";":
            end = i
        if end is not None:
            part = toks[start:end + 1]
            key = tuple(t.text for t in part if t.text not in _VOLATILE)
            yield key, src[part[0].start:part[-1].end]
            start = end + 1
        i += 1
