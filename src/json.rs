use crate::value::Value;

pub fn stringify(value: &Value) -> Result<String, String> {
    let mut out = String::new();
    write_json(value, &mut out)?;
    Ok(out)
}

fn write_json(value: &Value, out: &mut String) -> Result<(), String> {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            if !n.is_finite() {
                return Err("Cannot serialize NaN or Infinity to JSON.".to_string());
            }
            if n.fract() == 0.0 {
                if *n == 0.0 {
                    out.push('0');
                } else {
                    out.push_str(&format!("{:.0}", n));
                }
            } else {
                out.push_str(&n.to_string());
            }
        }
        Value::String(s) => write_json_string(s, out),
        Value::List(items) => {
            out.push('[');
            let borrowed = items.borrow();
            for (i, item) in borrowed.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_json(item, out)?;
            }
            out.push(']');
        }
        Value::Tuple(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_json(item, out)?;
            }
            out.push(']');
        }
        Value::Dict(entries) => {
            out.push('{');
            let borrowed = entries.borrow();
            for (i, (k, v)) in borrowed.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_json_string(k, out);
                out.push(':');
                write_json(v, out)?;
            }
            out.push('}');
        }
        Value::Instance(inst) => {
            out.push('{');
            let borrowed = inst.fields.borrow();
            let mut pairs: Vec<(&String, &Value)> = borrowed.iter().collect();
            pairs.sort_by_key(|(k, _)| *k);
            for (i, (k, v)) in pairs.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_json_string(k, out);
                out.push(':');
                write_json(v, out)?;
            }
            out.push('}');
        }
        other => {
            return Err(format!(
                "Cannot serialize value of type {} to JSON.",
                other.type_name()
            ))
        }
    }
    Ok(())
}

fn write_json_string(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

pub fn parse(input: &str) -> Result<Value, String> {
    let mut parser = JsonParser {
        chars: input.chars().collect(),
        pos: 0,
    };
    let val = parser.parse_value()?;
    parser.skip_ws();
    if parser.pos < parser.chars.len() {
        return Err(format!(
            "Unexpected trailing character '{}' at position {}.",
            parser.chars[parser.pos], parser.pos
        ));
    }
    Ok(val)
}

struct JsonParser {
    chars: Vec<char>,
    pos: usize,
}

impl JsonParser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn advance(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += 1;
        Some(ch)
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.pos += 1;
        }
    }

    fn expect_str(&mut self, expected: &str) -> Result<(), String> {
        for exp in expected.chars() {
            match self.advance() {
                Some(ch) if ch == exp => {}
                _ => return Err(format!("Expected '{}' at position {}.", expected, self.pos)),
            }
        }
        Ok(())
    }

    fn parse_value(&mut self) -> Result<Value, String> {
        self.skip_ws();
        match self.peek() {
            Some('n') => {
                self.expect_str("null")?;
                Ok(Value::Null)
            }
            Some('t') => {
                self.expect_str("true")?;
                Ok(Value::Bool(true))
            }
            Some('f') => {
                self.expect_str("false")?;
                Ok(Value::Bool(false))
            }
            Some('"') => Ok(Value::String(self.parse_string()?)),
            Some('[') => self.parse_array(),
            Some('{') => self.parse_object(),
            Some(c) if c == '-' || c.is_ascii_digit() => self.parse_number(),
            Some(other) => Err(format!(
                "Unexpected character '{}' in JSON at position {}.",
                other, self.pos
            )),
            None => Err("Unexpected end of JSON input.".to_string()),
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        if self.advance() != Some('"') {
            return Err("Expected '\"' to start JSON string.".to_string());
        }
        let mut out = String::new();
        while let Some(ch) = self.advance() {
            match ch {
                '"' => return Ok(out),
                '\\' => match self.advance() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('/') => out.push('/'),
                    Some('b') => out.push('\u{08}'),
                    Some('f') => out.push('\u{0C}'),
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('u') => {
                        let mut hex = String::with_capacity(4);
                        for _ in 0..4 {
                            match self.advance() {
                                Some(h) if h.is_ascii_hexdigit() => hex.push(h),
                                _ => {
                                    return Err("Invalid \\uXXXX escape in JSON string.".to_string())
                                }
                            }
                        }
                        let code = u32::from_str_radix(&hex, 16)
                            .map_err(|_| "Invalid unicode escape in JSON.".to_string())?;
                        let decoded = char::from_u32(code)
                            .ok_or_else(|| "Invalid unicode scalar in JSON.".to_string())?;
                        out.push(decoded);
                    }
                    _ => return Err("Invalid escape sequence in JSON string.".to_string()),
                },
                c if (c as u32) < 0x20 => {
                    return Err("Unescaped control character in JSON string.".to_string())
                }
                c => out.push(c),
            }
        }
        Err("Unterminated JSON string.".to_string())
    }

    fn parse_number(&mut self) -> Result<Value, String> {
        let start = self.pos;
        if self.peek() == Some('-') {
            self.pos += 1;
        }
        let digits_start = self.pos;
        while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
            self.pos += 1;
        }
        if self.pos == digits_start {
            return Err("Invalid JSON number.".to_string());
        }
        if self.peek() == Some('.') {
            self.pos += 1;
            let frac_start = self.pos;
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                self.pos += 1;
            }
            if self.pos == frac_start {
                return Err("Invalid decimal fraction in JSON number.".to_string());
            }
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some('+' | '-')) {
                self.pos += 1;
            }
            let exp_start = self.pos;
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                self.pos += 1;
            }
            if self.pos == exp_start {
                return Err("Invalid exponent in JSON number.".to_string());
            }
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        text.parse::<f64>()
            .map(Value::Number)
            .map_err(|_| format!("Invalid JSON number '{}'.", text))
    }

    fn parse_array(&mut self) -> Result<Value, String> {
        self.advance(); // '['
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(']') {
            self.advance();
            return Ok(Value::new_list(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(',') => {
                    self.advance();
                }
                Some(']') => {
                    self.advance();
                    return Ok(Value::new_list(items));
                }
                _ => return Err("Expected ',' or ']' in JSON array.".to_string()),
            }
        }
    }

    fn parse_object(&mut self) -> Result<Value, String> {
        self.advance(); // '{'
        let mut entries: Vec<(String, Value)> = Vec::new();
        self.skip_ws();
        if self.peek() == Some('}') {
            self.advance();
            return Ok(Value::new_dict(entries));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.advance() != Some(':') {
                return Err("Expected ':' after key in JSON object.".to_string());
            }
            let val = self.parse_value()?;
            if let Some((_, existing)) = entries.iter_mut().find(|(k, _)| k == &key) {
                *existing = val;
            } else {
                entries.push((key, val));
            }
            self.skip_ws();
            match self.peek() {
                Some(',') => {
                    self.advance();
                }
                Some('}') => {
                    self.advance();
                    return Ok(Value::new_dict(entries));
                }
                _ => return Err("Expected ',' or '}' in JSON object.".to_string()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_nested_json_values() {
        let input = r#"{"name":"Likha","version":1.1,"tags":["rust","vm"],"ok":true,"extra":null}"#;
        let parsed = parse(input).expect("json parse failed");
        let serialized = stringify(&parsed).expect("json stringify failed");
        assert_eq!(serialized, input);
    }

    #[test]
    fn rejects_malformed_json() {
        assert!(parse("{bad}").is_err());
        assert!(parse("[1, 2").is_err());
        assert!(parse("123 trailing").is_err());
    }
}
