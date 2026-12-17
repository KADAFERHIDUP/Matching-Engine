//! JSON secukupnya: menulis string dengan escape yang benar, dan membaca objek datar
//! (satu tingkat) berisi string, bilangan bulat tak negatif, true/false, atau null.
//! Apa pun di luar itu ditolak. Untuk API order, itu sudah semua yang dibutuhkan.

use std::collections::HashMap;

pub fn string(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            // Escape juga < > & supaya JSON aman disisipkan di mana pun.
            c if (c as u32) < 0x20 || c == '<' || c == '>' || c == '&' || c == '\u{2028}' || c == '\u{2029}' => {
                o.push_str(&format!("\\u{:04x}", c as u32))
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Str(String),
    Num(u64),
    Bool(bool),
    Null,
}

pub type Object = HashMap<String, Value>;

pub fn parse_object(input: &[u8]) -> Result<Object, &'static str> {
    let s = std::str::from_utf8(input).map_err(|_| "bukan UTF-8")?;
    let mut p = P { s: s.as_bytes(), i: 0 };
    p.ws();
    p.eat(b'{')?;
    let mut obj = Object::new();
    p.ws();
    if p.peek() == Some(b'}') {
        p.i += 1;
    } else {
        loop {
            p.ws();
            let k = p.string()?;
            p.ws();
            p.eat(b':')?;
            p.ws();
            let v = p.value()?;
            if obj.insert(k, v).is_some() {
                return Err("kunci ganda");
            }
            if obj.len() > 16 {
                return Err("terlalu banyak kunci");
            }
            p.ws();
            match p.next() {
                Some(b',') => continue,
                Some(b'}') => break,
                _ => return Err("diharapkan , atau }"),
            }
        }
    }
    p.ws();
    if p.i != p.s.len() {
        return Err("ada sisa setelah objek");
    }
    Ok(obj)
}

struct P<'a> {
    s: &'a [u8],
    i: usize,
}

impl P<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }
    fn next(&mut self) -> Option<u8> {
        let c = self.peek();
        self.i += 1;
        c
    }
    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\n' | b'\r' | b'\t')) {
            self.i += 1;
        }
    }
    fn eat(&mut self, c: u8) -> Result<(), &'static str> {
        if self.next() == Some(c) {
            Ok(())
        } else {
            Err("JSON tidak valid")
        }
    }
    fn lit(&mut self, word: &[u8]) -> Result<(), &'static str> {
        if self.s[self.i..].starts_with(word) {
            self.i += word.len();
            Ok(())
        } else {
            Err("JSON tidak valid")
        }
    }
    fn string(&mut self) -> Result<String, &'static str> {
        self.eat(b'"')?;
        let mut out = String::new();
        loop {
            match self.next() {
                None => return Err("string tidak ditutup"),
                Some(b'"') => return Ok(out),
                Some(b'\\') => match self.next() {
                    Some(b'"') => out.push('"'),
                    Some(b'\\') => out.push('\\'),
                    Some(b'/') => out.push('/'),
                    Some(b'n') => out.push('\n'),
                    Some(b't') => out.push('\t'),
                    Some(b'r') => out.push('\r'),
                    _ => return Err("escape tidak didukung"),
                },
                Some(c) if c < 0x20 => return Err("karakter kontrol"),
                Some(c) => {
                    // Salin satu karakter UTF-8 utuh.
                    let start = self.i - 1;
                    let len = match c {
                        0x00..=0x7f => 1,
                        0xc0..=0xdf => 2,
                        0xe0..=0xef => 3,
                        _ => 4,
                    };
                    let end = (start + len).min(self.s.len());
                    out.push_str(std::str::from_utf8(&self.s[start..end]).map_err(|_| "UTF-8 rusak")?);
                    self.i = end;
                }
            }
            if out.len() > 64 {
                return Err("string terlalu panjang");
            }
        }
    }
    fn value(&mut self) -> Result<Value, &'static str> {
        match self.peek() {
            Some(b'"') => Ok(Value::Str(self.string()?)),
            Some(b't') => self.lit(b"true").map(|_| Value::Bool(true)),
            Some(b'f') => self.lit(b"false").map(|_| Value::Bool(false)),
            Some(b'n') => self.lit(b"null").map(|_| Value::Null),
            Some(b'0'..=b'9') => {
                let start = self.i;
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.i += 1;
                }
                if matches!(self.peek(), Some(b'.' | b'e' | b'E')) {
                    return Err("hanya bilangan bulat");
                }
                let digits = &self.s[start..self.i];
                if digits.len() > 1 && digits[0] == b'0' {
                    return Err("angka diawali nol");
                }
                std::str::from_utf8(digits).unwrap().parse().map(Value::Num).map_err(|_| "angka terlalu besar")
            }
            Some(b'-') => Err("angka negatif tidak diizinkan"),
            _ => Err("nilai tidak didukung"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn membaca_order() {
        let o = parse_object(br#"{"side":"buy","type":"limit","tif":"GTC","price":1500000000,"qty":25}"#).unwrap();
        assert_eq!(o["side"], Value::Str("buy".into()));
        assert_eq!(o["price"], Value::Num(1_500_000_000));
    }

    #[test]
    fn menolak_yang_aneh() {
        for bad in [
            &br#"{"a":-1}"#[..],
            br#"{"a":1.5}"#,
            br#"{"a":{"b":1}}"#,
            br#"{"a":[1]}"#,
            br#"{"a":1,"a":2}"#,
            br#"{"a":1} x"#,
            br#"{"a":01}"#,
            br#"{"a":99999999999999999999999}"#,
            br#"[1]"#,
            br#"{"a":"\u0041"}"#,
        ] {
            assert!(parse_object(bad).is_err(), "{}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn escape_string() {
        assert_eq!(string("a\"b<\n"), r#""a\"b\u003c\n""#);
    }
}
