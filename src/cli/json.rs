//! JSON with comments and trailing commas, keeping the position of every value.

pub enum Value {
    /// The position of each key, the key, and its value.
    Object(Vec<(usize, String, Node)>),
    Array(Vec<Node>),
    String(String),
    /// Numbers, booleans and null.
    Other,
}

pub struct Node {
    pub start: usize,
    pub end: usize,
    pub value: Value,
}

impl Node {
    pub fn get(&self, key: &str) -> Option<&Node> {
        match &self.value {
            Value::Object(o) => o.iter().find(|(_, k, _)| k == key).map(|(.., v)| v),
            _ => None,
        }
    }
    pub fn str(&self) -> Option<&str> {
        match &self.value {
            Value::String(s) => Some(s),
            _ => None,
        }
    }
    pub fn items(&self) -> &[Node] {
        match &self.value {
            Value::Array(a) => a,
            _ => &[],
        }
    }
    /// The string under `key`.
    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.get(key)?.str()
    }
    /// The elements of the array under `key`.
    pub fn get_items(&self, key: &str) -> &[Node] {
        self.get(key).map_or(&[], Node::items)
    }
}

/// Parses a whole document.
pub fn parse(text: &str) -> Option<Node> {
    let mut p = Parser { text, i: 0 };
    let v = p.value()?;
    p.skip();
    (p.i == text.len()).then_some(v)
}

/// Parses the value at the start of `text` and ignores what follows.
pub fn parse_prefix(text: &str) -> Option<Node> {
    Parser { text, i: 0 }.value()
}

struct Parser<'a> {
    text: &'a str,
    i: usize,
}

impl Parser<'_> {
    fn rest(&self) -> &str {
        &self.text[self.i..]
    }
    /// Skips white space and comments.
    fn skip(&mut self) {
        loop {
            let rest = self.rest();
            let blank = rest.len()
                - rest
                    .trim_start_matches([' ', '\t', '\r', '\n', '\u{feff}'])
                    .len();
            self.i += match () {
                _ if blank > 0 => blank,
                _ if rest.starts_with("//") => rest.find('\n').unwrap_or(rest.len()),
                _ if rest.starts_with("/*") => rest.find("*/").map_or(rest.len(), |n| n + 2),
                _ => return,
            }
        }
    }
    fn eat(&mut self, c: char) -> bool {
        self.skip();
        let found = self.rest().starts_with(c);
        self.i += found as usize;
        found
    }
    fn value(&mut self) -> Option<Node> {
        self.skip();
        let start = self.i;
        let value = match self.rest().chars().next()? {
            '{' => {
                self.i += 1;
                let mut fields = Vec::new();
                while !self.eat('}') {
                    let at = self.i;
                    let key = self.string()?;
                    if !self.eat(':') {
                        return None;
                    }
                    fields.push((at, key, self.value()?));
                    if !self.eat(',') && !self.rest().starts_with('}') {
                        return None;
                    }
                }
                Value::Object(fields)
            }
            '[' => {
                self.i += 1;
                let mut items = Vec::new();
                while !self.eat(']') {
                    items.push(self.value()?);
                    if !self.eat(',') && !self.rest().starts_with(']') {
                        return None;
                    }
                }
                Value::Array(items)
            }
            '"' => Value::String(self.string()?),
            _ => {
                let rest = self.rest();
                let n = rest
                    .find(|c: char| !c.is_ascii_alphanumeric() && !"+-.".contains(c))
                    .unwrap_or(rest.len());
                if n == 0 {
                    return None;
                }
                self.i += n;
                Value::Other
            }
        };
        Some(Node {
            start,
            end: self.i,
            value,
        })
    }
    fn string(&mut self) -> Option<String> {
        let mut out = String::new();
        let mut chars = self.text[self.i..].char_indices();
        if chars.next()?.1 != '"' {
            return None;
        }
        loop {
            match chars.next()? {
                (n, '"') => {
                    self.i += n + 1;
                    return Some(out);
                }
                (_, '\\') => out.push(match chars.next()?.1 {
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    'b' => '\u{8}',
                    'f' => '\u{c}',
                    'u' => {
                        let hex: String =
                            (0..4).filter_map(|_| chars.next()).map(|c| c.1).collect();
                        char::from_u32(u32::from_str_radix(&hex, 16).ok()?).unwrap_or('\u{fffd}')
                    }
                    c => c,
                }),
                (_, c) => out.push(c),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn positions_and_comments() {
        let text = "// c\n{ \"a\": [1, \"x\\n\\u0041\",], /* } */ \"b\": {\"c\": null,}, }\n";
        let v = parse(text).unwrap();
        let a = v.get("a").unwrap();
        assert_eq!(&text[a.start..a.end], "[1, \"x\\n\\u0041\",]");
        assert_eq!(a.items()[1].str(), Some("x\nA"));
        assert!(v.get("b").unwrap().get("c").is_some());
        for bad in ["", "{", "{\"a\" 1}", "[1 2]", "{} x", "\"a"] {
            assert!(parse(bad).is_none(), "{bad}");
        }
    }
}
