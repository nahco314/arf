"""A small Rust lexer for property tests.

It checks, independently of arf's implementation, that formatting does not change what is written.
It does not parse. It only has to accept code that rustfmt accepts.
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
    """Index of the closing bracket that matches the opening one at toks[i]."""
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
    """Indices of tokens where changing whitespace may legitimately change the output (macro bodies, attributes, skipped items)."""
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
                    # up to the end of the next item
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
    """Add spaces at line starts and inside lines without touching line breaks or comments.

    If the formatter really formats, the result does not change. Where it does change, the formatter
    printed the original text (it gave up).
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
    """Remove newlines not adjacent to comments or blank lines, to get closer to code nobody formatted by hand."""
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


# Symbols that rustfmt's rules may add or remove. All other tokens must be preserved, in order.
_VOLATILE = {",", ";", "{", "}", "(", ")", "|"}


def _comment_words(text):
    """Comment content without its decoration (//, /*, leading *) and whitespace."""
    text = re.sub(r"^\s*(?://[/!]?|/\*[*!]?|\*(?!/))|\*/\s*$", " ", text, flags=re.M)
    return "".join(text.split())


def _drop_empty(code):
    """Drop the empty for<>, <> and where that rustfmt's rules remove, and normalize the brackets of vec!."""
    out = []
    code = list(code)
    for i in range(len(code) - 2):  # vec!(…) becomes vec![…]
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
    """(code tokens, set of words in use/mod/extern crate, which may be reordered or merged, multiset of comments)"""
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
                if [x.text for x in code[j - 2:j]] != ["{", "}"]:  # use a::{}; is removed
                    movable.update(x.text for x in code[i:j] if x.text not in _VOLATILE and x.text != "::")
                i = j + 1
                continue
        if t.text == "extern" and i + 1 < len(code) and code[i + 1].text == '"C"':
            seq.append("extern")  # extern fn and extern "C" fn are the same
            i += 2
            continue
        if t.text == "#" and i + 2 < len(code) and code[i + 1].text == "[" and code[i + 2].text == "derive":
            i += 3  # consecutive derives are merged
            while code[i].text != "]":
                if code[i].text not in _VOLATILE:
                    seq.append(code[i].text)
                i += 1
            i += 1
            continue
        if t.kind == "str":
            # indentation after a string continuation (\ + newline) is not significant
            seq.append(re.sub(r"\\\n\s*", "", t.text) if "r" not in t.text[:2] else t.text)
        elif t.text not in _VOLATILE:
            # split punctuation into characters, and normalize t.0.0 to 0 . 0
            split = t.text if t.kind == "punct" else t.text.replace(".", " . ").split() \
                if i and code[i - 1].text == "." else [t.text]
            seq.extend(split)
        i += 1
    return seq, movable, comments


def lost_content(before, after):
    """Describe the content lost or changed by formatting `before` into `after`, or None."""
    try:
        a, b = signature(before), signature(after)
    except (ValueError, IndexError) as e:
        return f"the output cannot be lexed: {e}"
    if a[2] != b[2]:
        gone, new = list((a[2] - b[2])), list((b[2] - a[2]))
        # splitting or joining, e.g. by wrapping, is allowed
        if sorted("".join(a[2].elements())) != sorted("".join(b[2].elements())):
            return f"comments changed: removed={gone[:3]} added={new[:3]}"
    if a[1] != b[1]:
        return f"use/mod/extern crate changed: removed={list(a[1]-b[1])[:5]} added={list(b[1]-a[1])[:5]}"
    if a[0] != b[0]:
        k = next((k for k, (x, y) in enumerate(zip(a[0], b[0])) if x != y), min(len(a[0]), len(b[0])))
        return f"tokens changed: {' '.join(a[0][max(0,k-4):k+5])!r} → {' '.join(b[0][max(0,k-4):k+5])!r}"
    return None


def items(src):
    """Yield (normalized tokens, original text) per top-level item. Used to find contradictions between divisions."""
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
