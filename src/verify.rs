//! 出力の安全確認。書き込む前に毎回、内容が失われていないことを確かめる。

use crate::ir::Printed;
use crate::lexer::{self, Error, T, Tokens};

fn fail<X>(at: u32, msg: &str) -> Result<X, Error> {
    Err(Error {
        offset: at,
        msg: format!("internal error: {msg}; the file is left unchanged"),
    })
}

/// 規則が落としてよい記号。
fn optional(k: T) -> bool {
    matches!(
        k,
        T::Comma
            | T::Semi
            | T::LParen
            | T::RParen
            | T::LBrace
            | T::RBrace
            | T::Pipe
            | T::Colon
            | T::Lt
            | T::Gt
    )
}

/// まとめた 2 つの derive の境目 `)] #[derive(` にあるか。
fn joins_derives(src: &str, t: &Tokens, i: u32) -> bool {
    const JOIN: [&str; 6] = [")", "]", "#", "[", "derive", "("];
    (0..6).any(|k| {
        i >= k
            && i - k + 6 <= t.len() as u32
            && (0..6).all(|n| t.text(src, i - k + n) == JOIN[n as usize])
    })
}

pub fn check(src: &str, t: &Tokens, p: &Printed, reordered: &[(u32, u32)]) -> Result<(), Error> {
    // 1. 入力のトークンとコメントが、ちょうど 1 度ずつ出ていること。
    let mut seen = vec![false; t.len()];
    let mut prev = 0;
    for &i in &p.toks {
        if i == u32::MAX {
            continue;
        }
        if std::mem::replace(&mut seen[i as usize], true) {
            return fail(t.start[i as usize], "a token was duplicated");
        }
        if i < prev && !reordered.iter().any(|&(a, b)| a <= i && prev < b) {
            return fail(t.start[i as usize], "tokens were reordered");
        }
        prev = i;
    }
    for i in 0..t.len() - 1 {
        // 条件のない `where` は落とす
        let empty_where =
            t.kind[i] == T::Where && matches!(t.kind[i + 1], T::LBrace | T::Semi | T::Eq);
        if !seen[i] && !optional(t.kind[i]) && !empty_where && !joins_derives(src, t, i as u32) {
            return fail(t.start[i], "a token was lost");
        }
    }
    let mut seen = vec![false; t.comments.len()];
    for &c in &p.comments {
        if std::mem::replace(&mut seen[c as usize], true) {
            return fail(t.comments[c as usize].start, "a comment was duplicated");
        }
    }
    if let Some(c) = seen.iter().position(|s| !s) {
        return fail(t.comments[c].start, "a comment was lost");
    }

    // 2. 出力を字句解析し直すと、出したつもりのトークンの列になること。
    let out = match lexer::lex(&p.text) {
        Ok(o) => o,
        Err(e) => return fail(0, &format!("the output cannot be read back ({})", e.msg)),
    };
    if out.comments.len() != t.comments.len() {
        return fail(0, "comments changed");
    }
    let mut j = 0;
    // `x.0 .0` を `x.0.0` と書くと 1 つの小数に読めるので、小数は途中から照合してよい。
    let mut rest = "";
    for &i in &p.toks {
        if i == u32::MAX {
            // 足した記号。種類は問わないが、識別子などではないこと。
            continue;
        }
        let want = t.text(src, i);
        if let Some(r) = rest.strip_prefix(want).filter(|_| !rest.is_empty()) {
            rest = r;
            continue;
        }
        while j < out.len() as u32 && out.text(&p.text, j) != want {
            if out.kind[j as usize] == T::Float && out.text(&p.text, j).starts_with(want) {
                rest = &out.text(&p.text, j)[want.len()..];
                break;
            }
            if !optional(out.kind[j as usize]) {
                return fail(t.start[i as usize], "the output differs from the input");
            }
            j += 1;
        }
        // `+=` などの 2 文字の記号が離れていないこと。
        if i > 0 && j > 0 && t.is_glued(i - 1) && !out.is_glued(j - 1) {
            return fail(t.start[i as usize], "an operator was split");
        }
        j += 1;
    }
    while j < out.len() as u32 - 1 {
        if !optional(out.kind[j as usize]) {
            return fail(0, "the output has extra tokens");
        }
        j += 1;
    }
    Ok(())
}
