//! 写入 JSON 节点的值：校验用户的文本，把字符串内容编码成 JSON 字符串字面量。
//!
//! 校验通过后**原样发送用户的字节**，不重新序列化：数字的字面量、键序、空白都是用户写的那样。
//! 见 doc/backend/json.md「写入的文本」。

use std::collections::HashSet;

use base64::{engine::general_purpose, Engine as _};
use serde::Deserialize;

use super::json::decode_string;
use crate::error::{AppError, AppResult, ErrorCode};

/// 写入的值。`ipc.ts` 的 `JsonInput`。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum JsonInput {
    /// 用户的 JSON 文本（UTF-8 字节）。校验后原样发送
    Json { base64: String },
    /// 字符串内容的字节，由后端编码成 JSON 字符串字面量
    String { base64: String },
}

/// 校验不过的原因，`ipc.ts` 的 `JsonInvalidReason`。位置是字节偏移，报错时换成行列。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Invalid {
    /// 不是正好一个 JSON 值：`offset` 是出错的字节（输入结束时是输入的长度）
    Syntax { offset: usize },
    /// 同一个对象里出现了两次的键：`offset` 是第二次出现处的引号。比较的是解掉转义之后的名字，和服务端一样
    DuplicateKey { offset: usize, name: Vec<u8> },
    /// 字符串输入的内容不是 UTF-8，JSON 字符串装不下
    NotUtf8,
}

/// 输入 → 要发给服务端的 JSON 字节。
pub(crate) fn encode(input: &JsonInput) -> AppResult<Vec<u8>> {
    match input {
        JsonInput::Json { base64 } => {
            let text = decode_base64(base64)?;
            validate(&text).map_err(|invalid| invalid_error(&text, invalid))?;
            Ok(text)
        }
        JsonInput::String { base64 } => {
            let bytes = decode_base64(base64)?;
            let text =
                String::from_utf8(bytes).map_err(|_| invalid_error(&[], Invalid::NotUtf8))?;
            serde_json::to_string(&text)
                .map(String::into_bytes)
                .map_err(|error| AppError::InvalidCommand(error.to_string()))
        }
    }
}

fn decode_base64(value: &str) -> AppResult<Vec<u8>> {
    general_purpose::STANDARD
        .decode(value)
        .map_err(|error| AppError::InvalidCommand(format!("Invalid base64 JSON input: {error}")))
}

/// `redis.json_invalid`：`reason`，`line` / `column`（从 1 起），重复键时还有 `name`。
fn invalid_error(text: &[u8], invalid: Invalid) -> AppError {
    let error = AppError::coded(ErrorCode::JsonInvalid);
    let error = match invalid {
        Invalid::Syntax { offset } => {
            let (line, column) = position(text, offset);
            error
                .arg("reason", "syntax")
                .arg("line", line)
                .arg("column", column)
        }
        Invalid::DuplicateKey { offset, name } => {
            let (line, column) = position(text, offset);
            error
                .arg("reason", "duplicateKey")
                .arg("line", line)
                .arg("column", column)
                .arg("name", String::from_utf8_lossy(&name).into_owned())
        }
        Invalid::NotUtf8 => error.arg("reason", "notUtf8"),
    };
    error.into()
}

/// 字节偏移 → 行列，都从 1 起。行按 `\n` 分；列是**行内的 UTF-8 字节序号**，与 serde_json 的 column 同一口径
/// （`ipc.ts` 的 `redis.json_invalid`）。前端把它换算成编辑器的列：中文一个字占 3 列字节，emoji 占 4。
fn position(text: &[u8], offset: usize) -> (usize, usize) {
    let before = &text[..offset.min(text.len())];
    let line_start = before
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |at| at + 1);
    let line = 1 + before.iter().filter(|byte| **byte == b'\n').count();
    (line, 1 + before.len() - line_start)
}

/// 正好一个 JSON 值（RFC 8259），任何层级都没有重复键。
///
/// 重复键要拒绝，因为各家保留的不是同一个（Dragonfly 留前一个，别家留后一个），写进去的就不是用户看到的。
/// 自己扫一遍而不是借 `serde_json`：要知道重复键第二次出现的位置，而且嵌套不设上限（服务端各有各的深度限制，
/// 由它们报）——扫描是迭代的，很深的输入也不会撑爆栈。
pub(crate) fn validate(text: &[u8]) -> Result<(), Invalid> {
    // 非 ASCII 字节只可能合法地出现在字符串里：整份先验 UTF-8，后面逐字节扫就不用管多字节序列
    if let Err(error) = std::str::from_utf8(text) {
        return Err(Invalid::Syntax {
            offset: error.valid_up_to(),
        });
    }
    let mut scan = Scanner { text, at: 0 };
    // 打开着的容器：对象带着已经出现过的键，数组是 None
    let mut open: Vec<Option<HashSet<Vec<u8>>>> = Vec::new();
    'value: loop {
        scan.skip_whitespace();
        match scan.peek() {
            Some(b'{') => {
                scan.at += 1;
                scan.skip_whitespace();
                if scan.peek() == Some(b'}') {
                    scan.at += 1;
                } else {
                    let mut keys = HashSet::new();
                    scan.key(&mut keys)?;
                    open.push(Some(keys));
                    continue 'value;
                }
            }
            Some(b'[') => {
                scan.at += 1;
                scan.skip_whitespace();
                if scan.peek() == Some(b']') {
                    scan.at += 1;
                } else {
                    open.push(None);
                    continue 'value;
                }
            }
            Some(b'"') => scan.string()?,
            Some(b't') => scan.word(b"true")?,
            Some(b'f') => scan.word(b"false")?,
            Some(b'n') => scan.word(b"null")?,
            Some(b'-' | b'0'..=b'9') => scan.number()?,
            _ => return Err(scan.fault()),
        }
        // 一个值读完了：接着是同一个容器的下一项、容器的结尾，或者（最外层）输入的结尾
        loop {
            scan.skip_whitespace();
            let Some(container) = open.last_mut() else {
                return if scan.at == text.len() {
                    Ok(())
                } else {
                    Err(scan.fault())
                };
            };
            match (scan.peek(), container) {
                (Some(b','), Some(keys)) => {
                    scan.at += 1;
                    scan.skip_whitespace();
                    scan.key(keys)?;
                    continue 'value;
                }
                (Some(b','), None) => {
                    scan.at += 1;
                    continue 'value;
                }
                (Some(b'}'), Some(_)) | (Some(b']'), None) => {
                    scan.at += 1;
                    open.pop();
                }
                _ => return Err(scan.fault()),
            }
        }
    }
}

struct Scanner<'a> {
    text: &'a [u8],
    at: usize,
}

impl Scanner<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.get(self.at).copied()
    }

    fn fault(&self) -> Invalid {
        Invalid::Syntax { offset: self.at }
    }

    fn skip_whitespace(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    /// 对象的一个键和它后面的冒号。键解掉转义再比较：`"a"` 与 `"\u0061"` 在服务端是同一个键。
    fn key(&mut self, keys: &mut HashSet<Vec<u8>>) -> Result<(), Invalid> {
        let start = self.at;
        if self.peek() != Some(b'"') {
            return Err(self.fault());
        }
        self.string()?;
        let name =
            decode_string(&self.text[start..self.at]).ok_or(Invalid::Syntax { offset: start })?;
        if keys.contains(&name) {
            return Err(Invalid::DuplicateKey {
                offset: start,
                name,
            });
        }
        keys.insert(name);
        self.skip_whitespace();
        if self.peek() != Some(b':') {
            return Err(self.fault());
        }
        self.at += 1;
        Ok(())
    }

    fn string(&mut self) -> Result<(), Invalid> {
        self.at += 1;
        loop {
            match self.peek() {
                None => return Err(self.fault()),
                Some(b'"') => {
                    self.at += 1;
                    return Ok(());
                }
                Some(b'\\') => {
                    self.at += 1;
                    match self.peek() {
                        Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => {
                            self.at += 1;
                        }
                        Some(b'u') => {
                            self.at += 1;
                            for _ in 0..4 {
                                if !self.peek().is_some_and(|byte| byte.is_ascii_hexdigit()) {
                                    return Err(self.fault());
                                }
                                self.at += 1;
                            }
                        }
                        _ => return Err(self.fault()),
                    }
                }
                // 控制字符必须转义
                Some(byte) if byte < 0x20 => return Err(self.fault()),
                Some(_) => self.at += 1,
            }
        }
    }

    fn word(&mut self, word: &[u8]) -> Result<(), Invalid> {
        let same = self.text[self.at..]
            .iter()
            .zip(word)
            .take_while(|(have, want)| have == want)
            .count();
        self.at += same;
        if same == word.len() {
            Ok(())
        } else {
            Err(self.fault())
        }
    }

    fn number(&mut self) -> Result<(), Invalid> {
        if self.peek() == Some(b'-') {
            self.at += 1;
        }
        match self.peek() {
            // 0 后面不能再跟数字：`01` 在下一个字符处报错
            Some(b'0') => self.at += 1,
            Some(b'1'..=b'9') => self.digits(),
            _ => return Err(self.fault()),
        }
        if self.peek() == Some(b'.') {
            self.at += 1;
            self.required_digits()?;
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.at += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.at += 1;
            }
            self.required_digits()?;
        }
        Ok(())
    }

    fn required_digits(&mut self) -> Result<(), Invalid> {
        if !self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
            return Err(self.fault());
        }
        self.digits();
        Ok(())
    }

    fn digits(&mut self) {
        while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
            self.at += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorArg;

    fn check(text: &str) -> Result<(), Invalid> {
        validate(text.as_bytes())
    }

    /// 校验不过时的 (reason, line, column, name)。
    fn fault(text: &str) -> (String, Option<i64>, Option<i64>, Option<String>) {
        let input = JsonInput::Json {
            base64: general_purpose::STANDARD.encode(text),
        };
        let payload = encode(&input).unwrap_err().payload();
        assert_eq!(payload.code, "redis.json_invalid");
        let int = |name: &str| match payload.args.get(name) {
            Some(ErrorArg::Int(value)) => Some(*value),
            _ => None,
        };
        let text = |name: &str| match payload.args.get(name) {
            Some(ErrorArg::Text(value)) => Some(value.clone()),
            _ => None,
        };
        (
            text("reason").unwrap(),
            int("line"),
            int("column"),
            text("name"),
        )
    }

    fn syntax_at(line: i64, column: i64) -> (String, Option<i64>, Option<i64>, Option<String>) {
        ("syntax".into(), Some(line), Some(column), None)
    }

    #[test]
    fn single_json_values_pass() {
        for text in [
            "0",
            "-0.0",
            "1.0",
            "123456789012345678901234567890",
            "1E5",
            "-1.5e-10",
            "true",
            "false",
            "null",
            r#""""#,
            r#""a\"b\\c\/\b\f\n\r\t\u00e9\ud83d\ude00""#,
            "\"中文😀\"",
            "[]",
            "{}",
            " \t\r\n [1, \"two\", {\"x\": [null]}] \n",
            r#"{"a":1,"b":{"a":2},"c":[{"a":3},{"a":4}]}"#,
            // 名字里的转义只是写法：解开后不同就不是重复
            r#"{"a":1,"\u0062":2}"#,
        ] {
            assert_eq!(check(text), Ok(()), "{text}");
        }
    }

    #[test]
    fn deep_nesting_is_left_to_the_server() {
        let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
        assert_eq!(check(&deep), Ok(()));
        let deep = format!("{}1{}", "{\"a\":".repeat(50_000), "}".repeat(50_000));
        assert_eq!(check(&deep), Ok(()));
    }

    #[test]
    fn anything_but_one_value_is_a_syntax_error_at_the_right_place() {
        // 空串、只有空白：在输入的结尾
        assert_eq!(fault(""), syntax_at(1, 1));
        assert_eq!(fault("  \n  "), syntax_at(2, 3));
        // 尾部多余的内容：指向它的第一个字符
        assert_eq!(fault("{\"a\":1} x"), syntax_at(1, 9));
        assert_eq!(fault("1 2"), syntax_at(1, 3));
        assert_eq!(fault("{}\n{}"), syntax_at(2, 1));
        // 结构
        assert_eq!(fault("[1,]"), syntax_at(1, 4));
        assert_eq!(fault("[,1]"), syntax_at(1, 2));
        assert_eq!(fault("{\"a\":1,}"), syntax_at(1, 8));
        assert_eq!(fault("{\"a\" 1}"), syntax_at(1, 6));
        assert_eq!(fault("{'a':1}"), syntax_at(1, 2));
        assert_eq!(fault("[1"), syntax_at(1, 3));
        assert_eq!(fault("[1}"), syntax_at(1, 3));
        // 数字
        assert_eq!(fault("01"), syntax_at(1, 2));
        assert_eq!(fault("1."), syntax_at(1, 3));
        assert_eq!(fault(".5"), syntax_at(1, 1));
        assert_eq!(fault("-"), syntax_at(1, 2));
        assert_eq!(fault("1e"), syntax_at(1, 3));
        assert_eq!(fault("+1"), syntax_at(1, 1));
        assert_eq!(fault("NaN"), syntax_at(1, 1));
        assert_eq!(fault("tru"), syntax_at(1, 4));
        assert_eq!(fault("nul1"), syntax_at(1, 4));
        // 字符串
        assert_eq!(fault("\"abc"), syntax_at(1, 5));
        assert_eq!(fault("\"a\tb\""), syntax_at(1, 3));
        assert_eq!(fault(r#""\x""#), syntax_at(1, 3));
        assert_eq!(fault(r#""\u12g4""#), syntax_at(1, 6));
        // BOM 不是 JSON
        assert_eq!(fault("\u{feff}1"), syntax_at(1, 1));
    }

    #[test]
    fn columns_are_utf8_byte_positions_within_the_line() {
        // 「中」「文」各 3 字节：x 是这一行的第 12 个字节
        assert_eq!(fault("[\"中文\", x]"), syntax_at(1, 12));
        // emoji 4 字节
        assert_eq!(fault("[\"😀\", x]"), syntax_at(1, 10));
        // 换行之后从 1 重新数，前一行的多字节字符不算
        assert_eq!(fault("[\"中文\",\n x]"), syntax_at(2, 2));
        // 重复键指向第二次出现的开引号
        assert_eq!(
            fault(r#"{"中":1,"中":2}"#),
            ("duplicateKey".into(), Some(1), Some(10), Some("中".into()))
        );
        assert_eq!(
            fault(r#"{"😀":1, "😀":2}"#),
            ("duplicateKey".into(), Some(1), Some(12), Some("😀".into()))
        );
        assert_eq!(
            fault("{\n  \"中\": 1,\n  \"中\": 2\n}"),
            ("duplicateKey".into(), Some(3), Some(3), Some("中".into()))
        );
    }

    #[test]
    fn invalid_utf8_is_a_syntax_error_at_the_bad_byte() {
        assert_eq!(validate(b"\"a\xffb\""), Err(Invalid::Syntax { offset: 2 }));
    }

    #[test]
    fn duplicate_keys_point_at_the_second_occurrence_at_any_depth() {
        assert_eq!(
            fault(r#"{"a":1,"a":2}"#),
            ("duplicateKey".into(), Some(1), Some(8), Some("a".into()))
        );
        // 嵌套层
        assert_eq!(
            fault("{\"o\": {\n  \"x\": 1,\n  \"x\": [2]\n}}"),
            ("duplicateKey".into(), Some(3), Some(3), Some("x".into()))
        );
        // 数组里的对象
        assert_eq!(fault(r#"[{"k":1},{"k":2,"k":3}]"#).0, "duplicateKey");
        // 换个写法也是同一个键：服务端比较的是解掉转义之后的名字
        assert_eq!(
            fault(r#"{"a":1,"\u0061":2}"#),
            ("duplicateKey".into(), Some(1), Some(8), Some("a".into()))
        );
        assert_eq!(
            fault(r#"{"\u0061":1,"a":2}"#),
            ("duplicateKey".into(), Some(1), Some(13), Some("a".into()))
        );
        // 代理对与它代表的字符
        assert_eq!(
            fault(r#"{"\ud83d\ude00":1,"😀":2}"#),
            ("duplicateKey".into(), Some(1), Some(19), Some("😀".into()))
        );
        // `\/` 就是 `/`
        assert_eq!(
            fault(r#"{"a\/b":1,"a/b":2}"#),
            ("duplicateKey".into(), Some(1), Some(11), Some("a/b".into()))
        );
        assert_eq!(
            fault(r#"{"é":1,"\u00e9":2}"#),
            ("duplicateKey".into(), Some(1), Some(9), Some("é".into()))
        );
        assert_eq!(fault(r#"{"":1,"":2}"#).3, Some(String::new()));
    }

    #[test]
    fn valid_text_is_sent_verbatim() {
        let text = "{ \"n\": 1.0 ,\"big\":123456789012345678901234567890, \"z\": -0.0 }";
        let input = JsonInput::Json {
            base64: general_purpose::STANDARD.encode(text),
        };
        assert_eq!(encode(&input).unwrap(), text.as_bytes());
    }

    #[test]
    fn string_input_becomes_a_json_string_literal() {
        let input = |bytes: &[u8]| JsonInput::String {
            base64: general_purpose::STANDARD.encode(bytes),
        };
        assert_eq!(
            encode(&input("a\"b\\c\n\u{1}中".as_bytes())).unwrap(),
            r#""a\"b\\c\n\u0001中""#.as_bytes()
        );
        assert_eq!(encode(&input(b"")).unwrap(), b"\"\"");
        let payload = encode(&input(&[b'a', 0xff])).unwrap_err().payload();
        assert_eq!(payload.code, "redis.json_invalid");
        assert_eq!(
            payload.args.get("reason"),
            Some(&ErrorArg::Text("notUtf8".into()))
        );
        assert_eq!(payload.args.get("line"), None);
    }

    #[test]
    fn inputs_deserialize_from_the_ipc_shape() {
        let input: JsonInput =
            serde_json::from_value(serde_json::json!({ "kind": "json", "base64": "MQ==" }))
                .unwrap();
        assert_eq!(
            input,
            JsonInput::Json {
                base64: "MQ==".into()
            }
        );
        let input: JsonInput =
            serde_json::from_value(serde_json::json!({ "kind": "string", "base64": "" })).unwrap();
        assert_eq!(input, JsonInput::String { base64: "".into() });
        let bad = JsonInput::Json { base64: "!".into() };
        assert_eq!(
            encode(&bad).unwrap_err().payload().code,
            "redis.invalid_command"
        );
    }
}
