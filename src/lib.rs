pub mod config;
pub mod fmt;
pub mod ir;
pub mod lexer;
pub mod parser;
pub mod tree;
mod verify;

pub use config::Config;
pub use lexer::Error;

/// ファイル 1 つを整形する。ファイルにも環境にも触れない。
pub fn format(src: &str, config: &Config) -> Result<String, Error> {
    let mut tokens = lexer::lex(src)?;
    if config.edition == config::Edition::E2015 {
        tokens.demote_async();
    }
    let tree = parser::parse(src, &tokens)?;
    // ファイル全体が `#![rustfmt::skip]`
    let Some((printed, reordered)) = fmt::build(src, &tokens, &tree, config) else {
        return Ok(src.to_string());
    };
    verify::check(src, &tokens, &printed, &reordered)?;
    let head = src[..tokens.prologue as usize].trim_end();
    let mut out = printed.text;
    if out.is_empty() {
        out.push('\n');
    }
    if !head.is_empty() {
        let rest = &src[head.len()..];
        let gap = rest[..rest.len() - rest.trim_start().len()]
            .matches('\n')
            .count();
        out.insert_str(0, if gap > 1 { "\n\n" } else { "\n" });
        out.insert_str(0, head);
    }
    if src.contains("\r\n") {
        out = out.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    Ok(out)
}
