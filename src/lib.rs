pub mod config;
pub mod fmt;
pub mod ir;
pub mod lexer;
pub mod parser;
mod rewrite;
pub mod tree;
mod verify;

pub use config::Config;
use config::NewlineStyle;
pub use lexer::Error;

/// ファイル 1 つを整形する。ファイルにも環境にも触れない。
pub fn format(src: &str, config: &Config) -> Result<String, Error> {
    let (tokens, tree) = read(src, config)?;
    let mut out = None;
    if rewrite::wanted(config)
        && let Some(new) = rewrite::rewrite(src, &tokens, &tree, config)?
    {
        let (tokens, tree) = read(&new, config)?;
        out = layout(&new, &tokens, &tree, config)?;
    }
    if out.is_none() {
        out = layout(src, &tokens, &tree, config)?;
    }
    let Some(mut out) = out else {
        return Ok(src.to_string());
    };
    let crlf = match config.newline_style {
        NewlineStyle::Auto => src.contains("\r\n"),
        NewlineStyle::Native => cfg!(windows),
        NewlineStyle::Unix => false,
        NewlineStyle::Windows => true,
    };
    if crlf || out.contains('\r') {
        out = out.replace("\r\n", "\n");
    }
    if crlf {
        out = out.replace('\n', "\r\n");
    }
    Ok(out)
}

fn read(src: &str, config: &Config) -> Result<(lexer::Tokens, tree::Tree), Error> {
    let mut tokens = lexer::lex(src)?;
    if config.edition == config::Edition::E2015 {
        tokens.demote_async();
    }
    let tree = parser::parse(src, &tokens)?;
    Ok((tokens, tree))
}

/// ファイル全体が `#![rustfmt::skip]` なら `None`。
fn layout(
    src: &str,
    tokens: &lexer::Tokens,
    tree: &tree::Tree,
    config: &Config,
) -> Result<Option<String>, Error> {
    let Some((printed, reordered)) = fmt::build(src, tokens, tree, config) else {
        return Ok(None);
    };
    verify::check(src, tokens, &printed, &reordered)?;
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
    Ok(Some(out))
}
