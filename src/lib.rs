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

/// Formats one file. Touches neither files nor the environment.
pub fn format(src: &str, config: &Config) -> Result<String, Error> {
    let mut f = Formatter::default();
    f.format(src, config)?;
    Ok(f.scratch.printed.text)
}

/// Formats files one after another, reusing the memory.
#[derive(Default)]
pub struct Formatter {
    tokens: lexer::Tokens,
    tree: tree::Tree,
    parser: parser::Buffers,
    scratch: fmt::Scratch,
}

impl Formatter {
    pub fn format(&mut self, src: &str, config: &Config) -> Result<&str, Error> {
        self.read(src, config)?;
        let has_cr = self.tokens.has_cr;
        let mut done = None;
        if rewrite::wanted(config)
            && let Some(new) = rewrite::rewrite(src, &self.tokens, &self.tree, config)?
        {
            self.read(&new, config)?;
            done = Some(self.layout(&new, config)?);
        }
        let done = match done {
            Some(d) => d,
            None => self.layout(src, config)?,
        };
        let out = &mut self.scratch.printed.text;
        if !done {
            out.clear();
            out.push_str(src);
            return Ok(out);
        }
        let crlf = match config.newline_style {
            NewlineStyle::Auto => has_cr && src.contains("\r\n"),
            NewlineStyle::Native => cfg!(windows),
            NewlineStyle::Unix => false,
            NewlineStyle::Windows => true,
        };
        if has_cr {
            *out = out.replace("\r\n", "\n");
        }
        if crlf {
            *out = out.replace('\n', "\r\n");
        }
        Ok(out)
    }

    fn read(&mut self, src: &str, config: &Config) -> Result<(), Error> {
        lexer::lex_into(src, &mut self.tokens)?;
        if config.edition == config::Edition::E2015 {
            self.tokens.demote_async();
        }
        parser::parse_into(src, &self.tokens, &mut self.parser, &mut self.tree)
    }

    /// `false` if the whole file is marked `#![rustfmt::skip]`.
    fn layout(&mut self, src: &str, config: &Config) -> Result<bool, Error> {
        let t = &self.tokens;
        if !fmt::build(src, t, &self.tree, config, &mut self.scratch) {
            return Ok(false);
        }
        // Nothing can be broken if nothing changed.
        if !src.is_empty() && self.scratch.printed.text == src {
            return Ok(true);
        }
        verify::check(src, t, &self.scratch.printed, &self.scratch.reordered)?;
        let head = src[..t.prologue as usize].trim_end();
        let out = &mut self.scratch.printed.text;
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
        Ok(true)
    }
}
