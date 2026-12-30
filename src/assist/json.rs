//! Just enough JSON to talk to a language server.

use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Value>),
    Obj(HashMap<String, Value>),
}

impl Value {
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(m) => m.get(key),
            _ => None,
        }
    }
    pub fn str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn arr(&self) -> Option<&[Value]> {
        match self {
            Value::Arr(a) => Some(a),
            _ => None,
        }
    }
}

/// Quote a string for use inside a JSON message.
pub fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 32 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn parse(text: &str) -> Option<Value> {
    value(&mut Parser { s: text, i: 0 }, 0)
}

struct Parser<'a> {
    s: &'a str,
    i: usize,
}

impl Parser<'_> {
    fn peek(&mut self) -> Option<u8> {
        let b = self.s.as_bytes();
        while b.get(self.i).is_some_and(u8::is_ascii_whitespace) {
            self.i += 1;
        }
        b.get(self.i).copied()
    }
    fn eat(&mut self, c: u8) -> bool {
        let found = self.peek() == Some(c);
        self.i += found as usize;
        found
    }
    fn next_char(&mut self) -> Option<char> {
        let c = self.s[self.i..].chars().next()?;
        self.i += c.len_utf8();
        Some(c)
    }
    fn hex(&mut self) -> Option<u32> {
        let h = self.s.get(self.i..self.i + 4)?;
        self.i += 4;
        u32::from_str_radix(h, 16).ok()
    }
    fn string(&mut self) -> Option<String> {
        if !self.eat(b'"') {
            return None;
        }
        let mut out = String::new();
        loop {
            match self.next_char()? {
                '"' => return Some(out),
                '\\' => out.push(match self.next_char()? {
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    'b' => '\x08',
                    'f' => '\x0c',
                    'u' => {
                        let mut n = self.hex()?;
                        if (0xD800..0xDC00).contains(&n) && self.s[self.i..].starts_with("\\u") {
                            self.i += 2;
                            let low = self.hex()?;
                            n = 0x10000 + ((n - 0xD800) << 10) + (low.checked_sub(0xDC00)? & 0x3FF);
                        }
                        char::from_u32(n).unwrap_or('\u{FFFD}')
                    }
                    other => other,
                }),
                c => out.push(c),
            }
        }
    }
}

fn value(p: &mut Parser, depth: u32) -> Option<Value> {
    if depth > 100 {
        return None;
    }
    Some(match p.peek()? {
        b'"' => Value::Str(p.string()?),
        b'{' => {
            p.i += 1;
            let mut m = HashMap::new();
            while !p.eat(b'}') {
                let k = p.string()?;
                if !p.eat(b':') {
                    return None;
                }
                m.insert(k, value(p, depth + 1)?);
                p.eat(b',');
            }
            Value::Obj(m)
        }
        b'[' => {
            p.i += 1;
            let mut a = Vec::new();
            while !p.eat(b']') {
                a.push(value(p, depth + 1)?);
                p.eat(b',');
            }
            Value::Arr(a)
        }
        _ => {
            let rest = &p.s[p.i..];
            let end = rest
                .find(|c: char| ",]} \t\r\n".contains(c))
                .unwrap_or(rest.len());
            p.i += end;
            match &rest[..end] {
                "null" => Value::Null,
                "true" => Value::Bool(true),
                "false" => Value::Bool(false),
                n => Value::Num(n.parse().ok()?),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let s = "a\"b\\c\n日本\u{1}";
        assert_eq!(parse(&quote(s)), Some(Value::Str(s.into())));
        let v = parse(r#"{"a":[1,true,null,"\ud83d\ude00"]}"#).unwrap();
        assert_eq!(v.get("a").unwrap().arr().unwrap()[3].str(), Some("😀"));
        assert_eq!(parse("{oops"), None);
    }
}
