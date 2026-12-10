//! JSON 文档的只读树：路径拼接、单个节点、对象的字段名单与一窗明细、数组的一窗明细、字符串节点的完整值。
//!
//! 定位符是**路径段数组**（`JsonSegment`），JSONPath 只在这里拼，前端从不拼。
//! 读路径不用 `MULTI`、不用脚本：只读 ACL 用户两样都没有。
//! 设计与四家服务端的实测见 doc/backend/json.md。

use std::borrow::Cow;
use std::fmt::Write as _;

use base64::{engine::general_purpose, Engine as _};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use super::json_input;
pub use super::json_input::JsonInput;
use crate::error::{AppError, AppResult, ErrorCode};
use crate::models::{JsonKind, JsonTextBudget, RedisText};
use crate::services::capabilities::{self, CapabilityId};
use crate::services::connection::{session_runtime, writable_runtime};
use crate::services::executor::{command_name, PipelineTarget, RedisExecutor};
use crate::services::key_type;
use crate::services::redis_values::{
    decode_key, optional_bytes, optional_value, single_path_match, text_from_bytes,
    text_from_bytes_limited,
};
use crate::services::values::{keep_ttl_refusal, FULL_VALUE_LIMIT, MEMBER_VALUE_LIMIT};
use crate::state::{AppState, RedisSessionRuntime};

/// 对象的字段数不超过它，展开时直接 `JSON.OBJKEYS`。
///
/// `OBJKEYS` 的开销随宽度线性增长（短键名约 90ns 一个），5 万个约 4.5ms，
/// 离 slowlog 的默认阈值 10ms 留出约 2 倍余量：默认动作不该出现在用户的 slowlog 里。
pub(crate) const OBJECT_KEYS_DEFAULT_LIMIT: u64 = 50_000;

/// 「仍然列出」（`force`）的硬门槛。比照「加载完整值」：20 万个键服务端约 18ms，
/// 20 万个 7 字节的名字按 `RedisText` 过 IPC 约 10 MB。名单取回之后还要按载荷复核，见 `listed_names`。
pub(crate) const OBJECT_KEYS_FORCE_LIMIT: u64 = 200_000;

/// 字段名单过 IPC 的上限，按序列化后的字节数算（`listed_names`）。
///
/// 与「加载完整值」过 IPC 的量同级：`FULL_VALUE_LIMIT` 的值 base64 后约 11 MB。取 12 MiB，
/// 让硬门槛那么宽、名字又不长（20 万个 18 字节以内的名字）的对象能「仍然列出」。
pub(crate) const OBJECT_KEYS_PAYLOAD_LIMIT: usize = 12 * 1024 * 1024;

/// 一窗最多多少个名字 / 下标。前端按虚拟化的可视区取窗，远小于它；它只防直接调用拼出一个巨大的 pipeline。
pub(crate) const WINDOW_LIMIT: usize = 500;

/// 第一批对每个节点发的四条命令，路径都是 `$` 形式：类型不符的那几条回 `[nil]`，不报错。
const PROBE_COMMANDS: [&str; 4] = ["JSON.TYPE", "JSON.OBJLEN", "JSON.ARRLEN", "JSON.STRLEN"];

/* ── IPC 形状 ─────────────────────────────────────────── */

/// 路径的一段：对象的字段名（字节，base64）或数组下标。路径是段数组，`[]` 是根。
///
/// 名字用字节传，和 key 名同一个理由：valkey-json 接受非 UTF-8 的字符串，字段名也一样。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum JsonSegment {
    Name { name: String },
    Index { index: u64 },
}

/// 一个节点的值摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum JsonValue {
    Object {
        len: u64,
    },
    Array {
        len: u64,
    },
    /// `bytes` 是 UTF-8 字节数（`JSON.STRLEN` 的口径）。`value` 为 `None`：超过 `MEMBER_VALUE_LIMIT`，
    /// 没有取，由「加载完整值」（`ValueRef::Json`）取。解不成 UTF-8 时是 base64，只读。
    String {
        bytes: u64,
        value: Option<RedisText>,
    },
    /// 服务端回的数字字面量原文：不经过任何数值转换，大整数、`1.0`、`-0.0` 原样。
    Number {
        literal: String,
    },
    Boolean {
        value: bool,
    },
    Null,
}

/// 窗口里的一格，也是单个节点的读取结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum JsonEntry {
    Ok {
        value: JsonValue,
    },
    /// 名字 / 下标已经不在了
    Missing,
    /// 两批读取之间被改过：不显示错配的值，给刷新。口径见 `classify` 与 `read_fetched`
    Stale,
    /// 这条路径用不了：服务端拒绝了它，或者名字拼不得（`name_quote`）
    Unaddressable,
}

/// 对象的字段名单。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum JsonObjectKeys {
    /// `names` 是 `JSON.OBJKEYS` 的完整名单。名字是定位符，**绝不截断**（`text_from_bytes`）。
    /// `len` 是名单的长度：和展开前 `OBJLEN` 报的数可能不同（两批之间有增删）。
    Listed { len: u64, names: Vec<RedisText> },
    /// 字段数超过默认门槛，没有发 `OBJKEYS`。`can_force`：没超过硬门槛，可以带 `force` 再请求一次。
    TooWide { len: u64, can_force: bool },
}

/// 数组的一窗。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JsonArrayWindow {
    /// 当前的 `JSON.ARRLEN`
    pub len: u64,
    /// 从 `start` 起的条目；数组变短时少于请求的 `count`
    pub entries: Vec<JsonEntry>,
}

/* ── 路径 ─────────────────────────────────────────────── */

/// 解码后的一段。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment {
    Name(Vec<u8>),
    Index(u64),
}

fn decode_path(path: &[JsonSegment]) -> AppResult<Vec<Segment>> {
    path.iter()
        .map(|segment| match segment {
            JsonSegment::Name { name } => general_purpose::STANDARD
                .decode(name)
                .map(Segment::Name)
                .map_err(|error| {
                    AppError::InvalidCommand(format!("Invalid base64 JSON field name: {error}"))
                }),
            JsonSegment::Index { index } => Ok(Segment::Index(*index)),
        })
        .collect()
}

/// 段数组 → JSONPath（字节）。**拼接规则只有这一份**，读写所有命令都用它。路上有拼不得的名字时是 `None`
/// （`name_quote`），这个节点「无法按路径访问」。名字按原始字节发，不要求是 UTF-8。下标写成 `[n]`。
fn json_path(path: &[Segment]) -> Option<Vec<u8>> {
    let mut out = vec![b'$'];
    for segment in path {
        push_segment(&mut out, segment)?;
    }
    Some(out)
}

fn child_path(parent: &[u8], name: &[u8]) -> Option<Vec<u8>> {
    let mut out = parent.to_vec();
    push_segment(&mut out, &Segment::Name(name.to_vec()))?;
    Some(out)
}

fn index_path(parent: &[u8], index: u64) -> Vec<u8> {
    let mut out = parent.to_vec();
    out.extend_from_slice(format!("[{index}]").as_bytes());
    out
}

/// 数组切片 `P[start:end]`，`end` 不含。四家都支持，越界部分不匹配（实测）。
fn slice_path(parent: &[u8], start: u64, end: u64) -> Vec<u8> {
    let mut out = parent.to_vec();
    out.extend_from_slice(format!("[{start}:{end}]").as_bytes());
    out
}

fn push_segment(out: &mut Vec<u8>, segment: &Segment) -> Option<()> {
    match segment {
        Segment::Name(name) => {
            let quote = name_quote(name)?;
            out.extend_from_slice(&[b'[', quote]);
            out.extend_from_slice(name);
            out.extend_from_slice(&[quote, b']']);
        }
        Segment::Index(index) => out.extend_from_slice(format!("[{index}]").as_bytes()),
    }
    Some(())
}

/// 字段名在路径里用哪种引号括起来；`None` 是拼不得。**引号里不转义任何字符。**
///
/// 不转义，是因为同一个服务端上不同命令对转义的解释不一样：Stack 7.2 的 `JSON.GET` / `JSON.TYPE` 会解掉单引号里的
/// `\'` 与 `\\`，`JSON.SET`、长度命令、`OBJKEYS`、`JSON.DEBUG` 却按字面找——`$['sq\'']` 读的是 `sq'`，写的却是 `sq\'`，
/// 有这个字段就静默写到它身上、读到它的长度与名单。没有转义，每条命令看到的就是同一个名字。
///
/// | 名字 | 写法 |
/// |---|---|
/// | 没有 `'`（也没有 `\`） | `$['…']`，原样 |
/// | 有 `'`，没有 `"`、`\`、控制字符 | `$["…"]`，原样 |
/// | 有 `\`；`'` 与 `"` 都有；有 `'` 又有控制字符；首尾是空白（`trimmed_by_parsers`） | 拼不得 |
///
/// 有 `'` 的名字放不进单引号（不转义就会提前结束），改用双引号；双引号在 valkey-json 上按 JSON 字符串解释，
/// 原样放的控制字符（U+0000–U+001F）不合法，读回 `[]`、写报 `SYNTAXERR`，所以不用。`\` 在两种引号里都是转义符，
/// 不转义就放不进去。实测（全部码点放在名字开头、中间、结尾，配上同名诱饵）：按这张表拼出的路径，读写在四家上
/// 都不会落到别的字段上，最坏是看得出来的拒绝（Dragonfly 认不了带 `'` 的名字）。拼不得的节点经父节点的文本读写。
fn name_quote(name: &[u8]) -> Option<u8> {
    if trimmed_by_parsers(name) || name.contains(&b'\\') {
        return None;
    }
    if !name.contains(&b'\'') {
        return Some(b'\'');
    }
    if name.contains(&b'"') || name.iter().any(|byte| *byte < 0x20) {
        return None;
    }
    Some(b'"')
}

/// 面包屑与「复制路径」的文本：名字是 ASCII 标识符写 `.name`，否则写 `['…']`（转义 `\` 与 `'`），
/// 下标 `[n]`，根 `$`。只给人看、给人复制，**不拿它发命令**（发命令的拼法是 `json_path`，不转义）；
/// 非 UTF-8 的字节显示成 U+FFFD。
pub fn display_path(path: &[JsonSegment]) -> AppResult<String> {
    Ok(display(&decode_path(path)?))
}

fn display(path: &[Segment]) -> String {
    let mut out = String::from("$");
    for segment in path {
        match segment {
            Segment::Name(name) if is_identifier(name) => {
                out.push('.');
                out.push_str(&String::from_utf8_lossy(name));
            }
            Segment::Name(name) => {
                out.push_str("['");
                for ch in String::from_utf8_lossy(name).chars() {
                    if ch == '\\' || ch == '\'' {
                        out.push('\\');
                    }
                    out.push(ch);
                }
                out.push_str("']");
            }
            Segment::Index(index) => {
                let _ = write!(out, "[{index}]");
            }
        }
    }
    out
}

fn is_identifier(name: &[u8]) -> bool {
    match name.split_first() {
        Some((first, rest)) => {
            (first.is_ascii_alphabetic() || *first == b'_')
                && rest.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_')
        }
        None => false,
    }
}

/// 名字首尾是空白字符：**不拿它拼路径**，这一格直接是 `unaddressable`（`name_quote`）。
///
/// 服务端的回复在这里不可信：有的实现解析路径时把引号里的首尾空白修剪掉，
/// 按修剪后的名字去找 —— 找到的是另一个字段（`$[' ab']` 读到 `ab` 的值），写入也一样落到那个字段上，都不报错。
///
/// 实测范围：U+0000–U+FFFF 全部码点（除代理项），加上 U+E0000–E007F、U+E0100–E01EF、U+1D173–1D17A、U+1BCA0–1BCA3
/// 等格式字符，各放在名字的开头、中间、结尾，配上修剪后的同名字段，四家逐个读。静默读错的只有：
/// RedisJSON（8 与 Stack 7.2）开头的 U+0020；Dragonfly 首尾的 U+0009–000D、U+0020、U+00A0、U+1680、U+2000–200A、
/// U+202F、U+205F、U+3000。valkey-json 没有。零宽与格式字符（U+FEFF、U+200B、U+180E、U+2060……）四家都不修剪：
/// RedisJSON 与 valkey-json 读对，Dragonfly 以错误拒绝。
///
/// 判据取 `char::is_whitespace`：它是上面那个集合再加 U+0085、U+2028、U+2029（Dragonfly 拒绝、别家读对），
/// 多挡三个字符，换一条不用逐字维护的规则。别的位置、别的字符由服务端的回复判断。
fn trimmed_by_parsers(name: &[u8]) -> bool {
    first_char(name).is_some_and(char::is_whitespace)
        || last_char(name).is_some_and(char::is_whitespace)
}

fn first_char(bytes: &[u8]) -> Option<char> {
    (1..=bytes.len().min(4)).find_map(|len| {
        std::str::from_utf8(&bytes[..len])
            .ok()
            .and_then(|text| text.chars().next())
    })
}

fn last_char(bytes: &[u8]) -> Option<char> {
    (1..=bytes.len().min(4)).find_map(|len| {
        std::str::from_utf8(&bytes[bytes.len() - len..])
            .ok()
            .and_then(|text| text.chars().next_back())
    })
}

/* ── 回复 ─────────────────────────────────────────────── */

fn fault(code: ErrorCode) -> AppError {
    AppError::coded(code).into()
}

fn unexpected(command: &str, value: &redis::Value) -> AppError {
    AppError::RedisCommandFailed(format!("Unexpected {command} reply: {value:?}"))
}

/// 一批命令。第一格恒为 `TYPE key`：key 不在了或不再是 JSON，整个请求报 `redis.json_key_changed`，
/// 这样就不用去解析各家三种「类型不对」的错误文本。
struct Batch {
    pipe: redis::Pipeline,
    /// (命令名, 它的 NOPERM 是不是整个请求的错误)
    commands: Vec<(&'static str, bool)>,
}

impl Batch {
    fn new(key: &[u8]) -> Self {
        let mut batch = Batch {
            pipe: redis::pipe(),
            commands: Vec::new(),
        };
        batch.push("TYPE", key, None);
        batch
    }

    fn push(&mut self, command: &'static str, key: &[u8], path: Option<&[u8]>) {
        self.push_args(command, &[key], path, true);
    }

    /// 拿不到也无妨的一格（内存估计）：被 ACL 挡掉读成「没有」，不让整个请求失败。
    fn push_optional(&mut self, command: &'static str, args: &[&[u8]], path: Option<&[u8]>) {
        self.push_args(command, args, path, false);
    }

    fn push_args(
        &mut self,
        command: &'static str,
        args: &[&[u8]],
        path: Option<&[u8]>,
        required: bool,
    ) {
        let pipe = self.pipe.cmd(command);
        for arg in args {
            pipe.arg(*arg);
        }
        if let Some(path) = path {
            pipe.arg(path);
        }
        self.commands.push((command, required));
    }

    /// 第一批对一个节点的四条：`TYPE`、`OBJLEN`、`ARRLEN`、`STRLEN`。
    fn probe(&mut self, key: &[u8], path: &[u8]) {
        for command in PROBE_COMMANDS {
            self.push(command, key, Some(path));
        }
    }

    async fn send(self, executor: &mut RedisExecutor, key: &[u8]) -> AppResult<Vec<redis::Value>> {
        let reply = executor
            .query_pipeline_raw(self.pipe, PipelineTarget::Key(key))
            .await?;
        check_reply(&self.commands, &reply)?;
        Ok(reply)
    }
}

/// 一批的回复先过这一关：任何一格 `NOPERM` 都是权限问题，整个请求报 `PermissionDenied`
/// （不能把它当成「这条路径用不了」），可有可无的那几格除外；第一格必须说 key 还是 JSON。
fn check_reply(commands: &[(&str, bool)], reply: &[redis::Value]) -> AppResult<()> {
    for ((command, required), cell) in commands.iter().zip(reply) {
        if let redis::Value::ServerError(error) = cell {
            if *required && error.kind() == Some(redis::ServerErrorKind::NoPerm) {
                return Err(AppError::from_server_error(command, error));
            }
        }
    }
    match reply.first() {
        Some(redis::Value::ServerError(error)) => Err(AppError::from_server_error("TYPE", error)),
        cell if key_type::key_type_cell(cell).as_deref() == Some(key_type::JSON) => Ok(()),
        _ => Err(fault(ErrorCode::JsonKeyChanged)),
    }
}

/// 一条 `$` 路径命令的回复，归一成它对一个节点说了什么。
#[derive(Debug, Clone, Copy, PartialEq)]
enum Cell<'a> {
    /// 恰好匹配一处：那一项（类型词、长度；类型不符时是 nil）。RESP3 下 `JSON.TYPE` 多包的一层留给读的人剥
    One(&'a redis::Value),
    /// `[]`：路径不存在
    NoMatch,
    /// nil：key 不存在 —— valkey-json 的 `JSON.TYPE` 对它不认的路径也回 nil
    Nil,
    /// 服务端以错误拒绝了这条命令
    Rejected,
    /// 匹配了多处：服务端没把我们拼的名字当成一个名字
    Many,
    /// 切片的这一位已经没有了：同一批里前一条切片还有它，数组在两条命令之间变短了
    Gone,
}

/// 单个路径的命令：回复是「每个匹配一项」的数组。
fn path_cell(cell: Option<&redis::Value>) -> Cell<'_> {
    match cell {
        None | Some(redis::Value::ServerError(_)) => Cell::Rejected,
        Some(redis::Value::Nil) => Cell::Nil,
        Some(redis::Value::Array(items)) => match items.as_slice() {
            [] => Cell::NoMatch,
            [only] => Cell::One(only),
            _ => Cell::Many,
        },
        // 旧式路径的裸回复。我们只发 `$` 路径，这里只是不把它读丢
        Some(other) => Cell::One(other),
    }
}

/// 切片命令（`P[a:b]`）的第 `index` 项：回复是切片里每个元素一项、按位置排列。
fn slice_cell(cell: Option<&redis::Value>, index: usize) -> Cell<'_> {
    match cell {
        None | Some(redis::Value::ServerError(_)) => Cell::Rejected,
        Some(redis::Value::Nil) => Cell::Nil,
        Some(redis::Value::Array(items)) => items.get(index).map_or(Cell::Gone, Cell::One),
        Some(_) => Cell::Rejected,
    }
}

/// `JSON.TYPE` 匹配到的那一项 → 种类。RESP3 下 RedisJSON 对不存在的 key 回 `[nil]`，读成 `Ok(None)`。
fn kind_of(found: &redis::Value) -> AppResult<Option<JsonKind>> {
    if single_path_match(Some(found)) == Some(&redis::Value::Nil) {
        return Ok(None);
    }
    JsonKind::from_type_reply(Some(found))
        .map(Some)
        .ok_or_else(|| unexpected("JSON.TYPE", found))
}

/// 长度命令（`OBJLEN` / `ARRLEN` / `STRLEN`）的一格。
enum Length {
    Known(u64),
    /// `[nil]`：这条命令执行时节点已经不是这个种类
    WrongType,
    /// 切片的这一位没有了
    Gone,
    /// 没有匹配、被拒、nil：路径对这条命令用不了，或者 key 在这一批中途被删了
    Absent,
}

fn length_of(cell: Cell<'_>) -> Length {
    match cell {
        Cell::One(found) => match optional_value::<u64>(single_path_match(Some(found))) {
            Some(length) => Length::Known(length),
            None => Length::WrongType,
        },
        Cell::Gone => Length::Gone,
        _ => Length::Absent,
    }
}

/// 第一批里一个节点读完之后的去向。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Probe {
    /// 已有定论
    Settled(JsonEntry),
    /// 标量：第二批按路径 `GET`，种类以 GET 回来的字面量为准
    Fetch,
    /// 路径用不了 —— 或者 key 恰好在这一批中途被删了、被换成了别的类型，从这几格分不出来
    /// （key 被换掉时每一格都是 `WRONGTYPE`，和路径被拒一样是错误）。由下一批的 `TYPE key` 定论：
    /// key 还是 JSON 就是 `unaddressable`
    Doubtful,
}

fn settled(value: JsonValue) -> Probe {
    Probe::Settled(JsonEntry::Ok { value })
}

/// 第一批的四格（`TYPE`、`OBJLEN`、`ARRLEN`、`STRLEN`）→ 这个节点的去向。
///
/// `JSON.TYPE` 只用来分容器与标量：标量的种类等 `GET` 回来的字面量定（Dragonfly 把超出 i64 的整数报成 string，
/// 它的 `STRLEN` 是数字的位数）。过期（`stale`）在这一批里只有一种：`TYPE` 说的种类，对应的长度命令却回 `[nil]`
/// （两条命令之间换了种类），或者切片的长度那一位已经没有了（数组变短）。
/// `TYPE` 说有、长度命令却没有匹配或被拒（这条命令认不了这条路径，或者 key 在两条命令之间没了），是 `Doubtful`。
/// 被以错误拒绝也是 `Doubtful`，不直接定成 `unaddressable`：key 在这一批中途被换成别的类型时每一格都报错，
/// 要让第二批的 `TYPE key` 来分辨。
fn classify(
    type_cell: Cell<'_>,
    objlen: Cell<'_>,
    arrlen: Cell<'_>,
    strlen: Cell<'_>,
) -> AppResult<Probe> {
    let found = match type_cell {
        Cell::One(found) => found,
        Cell::NoMatch | Cell::Gone => return Ok(Probe::Settled(JsonEntry::Missing)),
        Cell::Many => return Ok(Probe::Settled(JsonEntry::Unaddressable)),
        Cell::Rejected | Cell::Nil => return Ok(Probe::Doubtful),
    };
    let Some(kind) = kind_of(found)? else {
        return Ok(Probe::Doubtful);
    };
    let container = |length: Length, value: fn(u64) -> JsonValue| match length {
        Length::Known(len) => settled(value(len)),
        Length::WrongType | Length::Gone => Probe::Settled(JsonEntry::Stale),
        Length::Absent => Probe::Doubtful,
    };
    Ok(match kind {
        JsonKind::Object => container(length_of(objlen), |len| JsonValue::Object { len }),
        JsonKind::Array => container(length_of(arrlen), |len| JsonValue::Array { len }),
        JsonKind::String => match length_of(strlen) {
            // 太大的字符串第二批不取：JSON 字符串没有范围读取
            Length::Known(bytes) if bytes > MEMBER_VALUE_LIMIT as u64 => {
                settled(JsonValue::String { bytes, value: None })
            }
            Length::Known(_) => Probe::Fetch,
            Length::WrongType | Length::Gone => Probe::Settled(JsonEntry::Stale),
            Length::Absent => Probe::Doubtful,
        },
        JsonKind::Number | JsonKind::Boolean | JsonKind::Null => Probe::Fetch,
    })
}

/* ── 值的原文 ─────────────────────────────────────────── */

/// `JSON.GET key <path>` 的回复是「每个匹配一项」的 JSON 数组。切成各项的**原文字节**，不经过任何数值转换。
///
/// 用 `serde_json` 的 `RawValue` 切：它只定位，不解释数字。valkey-json 接受非 UTF-8 的字符串，
/// 回复可能不是合法 UTF-8，而 `serde_json` 只吃 UTF-8 —— 所以先把非法字节逐个换成等长的 `?` 再切，
/// 按偏移回到原始字节上取。非法字节只可能出现在字符串里（别处就不是 JSON 了），换成 `?` 不改变结构。
/// 不是一个 JSON 数组时为 `None`。
fn split_matches(reply: &[u8]) -> Option<Vec<&[u8]>> {
    let placeholder = utf8_placeholder(reply);
    let text = std::str::from_utf8(&placeholder).ok()?;
    let items: Vec<&RawValue> = serde_json::from_str(text).ok()?;
    let base = text.as_ptr() as usize;
    Some(
        items
            .iter()
            .map(|item| {
                let start = item.get().as_ptr() as usize - base;
                &reply[start..start + item.get().len()]
            })
            .collect(),
    )
}

/// 非法 UTF-8 的字节逐个换成 `?`，长度不变。
fn utf8_placeholder(bytes: &[u8]) -> Cow<'_, [u8]> {
    if std::str::from_utf8(bytes).is_ok() {
        return Cow::Borrowed(bytes);
    }
    let mut out = bytes.to_vec();
    let mut at = 0;
    while let Err(error) = std::str::from_utf8(&out[at..]) {
        let start = at + error.valid_up_to();
        let end = start + error.error_len().unwrap_or(out.len() - start);
        out[start..end].fill(b'?');
        at = end;
    }
    Cow::Owned(out)
}

/// 一个 JSON 值的原文 → 它是什么。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Literal {
    Container,
    /// 解掉 JSON 转义之后的字节
    String(Vec<u8>),
    Number(String),
    Boolean(bool),
    Null,
}

fn literal(raw: &[u8]) -> Option<Literal> {
    match raw.first()? {
        b'{' | b'[' => Some(Literal::Container),
        b'"' => decode_string(raw).map(Literal::String),
        b't' if raw == b"true" => Some(Literal::Boolean(true)),
        b'f' if raw == b"false" => Some(Literal::Boolean(false)),
        b'n' if raw == b"null" => Some(Literal::Null),
        b'-' | b'0'..=b'9' => std::str::from_utf8(raw)
            .ok()
            .map(|text| Literal::Number(text.to_string())),
        _ => None,
    }
}

/// JSON 字符串字面量（含两头的引号）→ 字节。
///
/// 解码到字节而不是 `String`：valkey-json 里的字符串可以不是 UTF-8，原始字节原样保留。
/// `\uXXXX` 按 UTF-8 编码；落单的代理项（服务端理论上不会产出）编成三字节的广义 UTF-8，
/// 于是整个值不是合法 UTF-8，按 base64 给出。
pub(super) fn decode_string(raw: &[u8]) -> Option<Vec<u8>> {
    let body = raw.strip_prefix(b"\"")?.strip_suffix(b"\"")?;
    let mut out = Vec::with_capacity(body.len());
    let mut bytes = body.iter().copied();
    while let Some(byte) = bytes.next() {
        if byte != b'\\' {
            out.push(byte);
            continue;
        }
        match bytes.next()? {
            b'"' => out.push(b'"'),
            b'\\' => out.push(b'\\'),
            b'/' => out.push(b'/'),
            b'b' => out.push(0x08),
            b'f' => out.push(0x0c),
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'u' => {
                let unit = hex4(&mut bytes)?;
                let code = if (0xd800..0xdc00).contains(&unit) {
                    // 高代理项：后面紧跟 `\uDC00`–`\uDFFF` 才成对
                    let mut ahead = bytes.clone();
                    match (ahead.next(), ahead.next(), hex4(&mut ahead)) {
                        (Some(b'\\'), Some(b'u'), Some(low)) if (0xdc00..0xe000).contains(&low) => {
                            bytes = ahead;
                            0x10000 + ((unit - 0xd800) << 10) + (low - 0xdc00)
                        }
                        _ => unit,
                    }
                } else {
                    unit
                };
                push_code_point(&mut out, code);
            }
            _ => return None,
        }
    }
    Some(out)
}

fn hex4(bytes: &mut impl Iterator<Item = u8>) -> Option<u32> {
    let mut value = 0;
    for _ in 0..4 {
        value = value * 16 + char::from(bytes.next()?).to_digit(16)?;
    }
    Some(value)
}

fn push_code_point(out: &mut Vec<u8>, code: u32) {
    match char::from_u32(code) {
        Some(ch) => out.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes()),
        // 落单的代理项（U+D800–U+DFFF）：三字节形式，不是合法 UTF-8
        None => out.extend_from_slice(&[
            0xe0 | (code >> 12) as u8,
            0x80 | ((code >> 6) & 0x3f) as u8,
            0x80 | (code & 0x3f) as u8,
        ]),
    }
}

/// 字符串的值摘要：超过成员值上限的不带值（两批之间被写大了也一样）。
fn string_value(bytes: &[u8]) -> JsonValue {
    JsonValue::String {
        bytes: bytes.len() as u64,
        value: (bytes.len() <= MEMBER_VALUE_LIMIT).then(|| text_from_bytes(bytes)),
    }
}

/// 第二批里一条 `JSON.GET key P` 的回复 → 这一格。
///
/// 第一批判定它是标量才会发 `GET`；回来的却是容器，就是两批之间被改了 —— `stale`，不把容器的原文当值显示。
/// 标量之间换了种类不算过期：显示的种类与值都出自这一条回复，彼此一致；这也是 Dragonfly 的大整数
/// （第一批 `TYPE` 说 string）不被误判的原因。
fn read_fetched(cell: Option<&redis::Value>) -> AppResult<JsonEntry> {
    let reply = match cell {
        None | Some(redis::Value::ServerError(_)) => return Ok(JsonEntry::Unaddressable),
        Some(redis::Value::Nil) => return Ok(JsonEntry::Missing),
        Some(reply) => reply,
    };
    let bytes = optional_bytes(Some(reply)).ok_or_else(|| unexpected("JSON.GET", reply))?;
    let matches = split_matches(&bytes).ok_or_else(|| unexpected("JSON.GET", reply))?;
    let raw = match matches.as_slice() {
        [] => return Ok(JsonEntry::Missing),
        [only] => *only,
        _ => return Ok(JsonEntry::Unaddressable),
    };
    let value = match literal(raw).ok_or_else(|| unexpected("JSON.GET", reply))? {
        Literal::Container => return Ok(JsonEntry::Stale),
        Literal::String(bytes) => string_value(&bytes),
        Literal::Number(literal) => JsonValue::Number { literal },
        Literal::Boolean(value) => JsonValue::Boolean { value },
        Literal::Null => JsonValue::Null,
    };
    Ok(JsonEntry::Ok { value })
}

/* ── 读 ───────────────────────────────────────────────── */

/// 补发一批只有 `TYPE key` 的：key 不在了或不再是 JSON 就是 `redis.json_key_changed`。
async fn confirm_key(executor: &mut RedisExecutor, key: &[u8]) -> AppResult<()> {
    Batch::new(key).send(executor, key).await.map(|_| ())
}

/// 走不下去时的定论：路径用不了，或者 key 已经不在了 / 被换了类型。用 `confirm_key` 分辨。
async fn unaddressable_or_gone(executor: &mut RedisExecutor, key: &[u8]) -> AppError {
    match confirm_key(executor, key).await {
        Ok(()) => fault(ErrorCode::JsonPathUnaddressable),
        Err(error) => error,
    }
}

/// 以单个路径为目标的请求，目标（或窗口的父节点）必须是 `expected` 这个种类。
#[derive(Debug, PartialEq, Eq)]
enum Target {
    /// 种类对；带着长度命令的读数（发了的话）
    Found(Option<u64>),
    /// 路径用不了，或 key 在这一批中途被删了、换了类型，见 `Probe::Doubtful`
    Doubtful,
}

fn check_target(
    type_cell: Cell<'_>,
    length: Option<Cell<'_>>,
    expected: JsonKind,
) -> AppResult<Target> {
    let found = match type_cell {
        Cell::One(found) => found,
        Cell::NoMatch | Cell::Gone => return Err(fault(ErrorCode::JsonPathMissing)),
        Cell::Many => return Err(fault(ErrorCode::JsonPathUnaddressable)),
        // 被拒同 nil：key 中途被换成别的类型时这一格是 WRONGTYPE，要复核 TYPE key
        Cell::Rejected | Cell::Nil => return Ok(Target::Doubtful),
    };
    match kind_of(found)? {
        None => return Ok(Target::Doubtful),
        Some(kind) if kind != expected => return Err(fault(ErrorCode::JsonNodeChanged)),
        Some(_) => {}
    }
    match length.map(length_of) {
        None => Ok(Target::Found(None)),
        Some(Length::Known(len)) => Ok(Target::Found(Some(len))),
        Some(Length::WrongType | Length::Gone) => Err(fault(ErrorCode::JsonNodeChanged)),
        Some(Length::Absent) => Ok(Target::Doubtful),
    }
}

async fn require_target(
    executor: &mut RedisExecutor,
    key: &[u8],
    type_cell: Cell<'_>,
    length: Option<Cell<'_>>,
    expected: JsonKind,
) -> AppResult<Option<u64>> {
    match check_target(type_cell, length, expected)? {
        Target::Found(len) => Ok(len),
        Target::Doubtful => Err(unaddressable_or_gone(executor, key).await),
    }
}

/// 要不要发第二批：有标量要取，或者有待定的格子（要第二批第一格的 `TYPE key` 来定论）。
/// 都已有定论就不发。
fn needs_second_batch(probes: &[(Probe, Vec<u8>)]) -> bool {
    probes
        .iter()
        .any(|(probe, _)| !matches!(probe, Probe::Settled(_)))
}

/// 第二批的回复（第一格 `TYPE key` 已由 `check_reply` 验过）→ 每一格的结论，以及要不要再复核一次 key。
///
/// 待定的格子：第二批的 `TYPE key` 说 key 还是 JSON，就是路径用不了。`GET` 被以错误拒绝也要复核：
/// key 可能在 `TYPE key` 之后、这条 `GET` 之前被换成了别的类型。
fn finish(
    probes: Vec<(Probe, Vec<u8>)>,
    reply: &[redis::Value],
) -> AppResult<(Vec<JsonEntry>, bool)> {
    let mut gets = reply.iter().skip(1);
    let mut recheck = false;
    let entries = probes
        .into_iter()
        .map(|(probe, _)| match probe {
            Probe::Settled(entry) => Ok(entry),
            Probe::Doubtful => Ok(JsonEntry::Unaddressable),
            Probe::Fetch => {
                let cell = gets.next();
                recheck |= matches!(cell, None | Some(redis::Value::ServerError(_)));
                read_fetched(cell)
            }
        })
        .collect::<AppResult<Vec<_>>>()?;
    Ok((entries, recheck))
}

/// 第二批：`TYPE key`，再给每个要取值的节点一条 `JSON.GET`。
async fn settle(
    executor: &mut RedisExecutor,
    key: &[u8],
    probes: Vec<(Probe, Vec<u8>)>,
) -> AppResult<Vec<JsonEntry>> {
    if !needs_second_batch(&probes) {
        return finish(probes, &[]).map(|(entries, _)| entries);
    }
    let mut second = Batch::new(key);
    for (probe, path) in &probes {
        if *probe == Probe::Fetch {
            second.push("JSON.GET", key, Some(path));
        }
    }
    let reply = second.send(executor, key).await?;
    let (entries, recheck) = finish(probes, &reply)?;
    if recheck {
        confirm_key(executor, key).await?;
    }
    Ok(entries)
}

fn invalid_window(what: &str, count: usize) -> AppError {
    AppError::InvalidCommand(format!(
        "A JSON window takes at most {WINDOW_LIMIT} {what}, got {count}"
    ))
}

fn decode_names(names_base64: &[String]) -> AppResult<Vec<Vec<u8>>> {
    if names_base64.len() > WINDOW_LIMIT {
        return Err(invalid_window("names", names_base64.len()));
    }
    names_base64
        .iter()
        .map(|name| {
            general_purpose::STANDARD.decode(name).map_err(|error| {
                AppError::InvalidCommand(format!("Invalid base64 JSON field name: {error}"))
            })
        })
        .collect()
}

/// 解码并拼出路径：有拼不得的名字（`name_quote`）就是 `redis.json_path_unaddressable`，什么都不发。
fn target_path(path: &[JsonSegment]) -> AppResult<(Vec<Segment>, Vec<u8>)> {
    let segments = decode_path(path)?;
    let target = json_path(&segments).ok_or_else(|| fault(ErrorCode::JsonPathUnaddressable))?;
    Ok((segments, target))
}

/// 单个节点（`path` 为空是根）。路径被服务端拒绝是 `redis.json_path_unaddressable`；
/// 不在了、两批之间被改了是 `missing` / `stale` 这一格。
pub async fn get_node(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    path: &[JsonSegment],
) -> AppResult<JsonEntry> {
    let key = key.as_ref();
    let (_, target) = target_path(path)?;
    let runtime = session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;

    let mut first = Batch::new(key);
    first.probe(key, &target);
    let reply = first.send(&mut executor, key).await?;
    let probe = classify(
        path_cell(reply.get(1)),
        path_cell(reply.get(2)),
        path_cell(reply.get(3)),
        path_cell(reply.get(4)),
    )?;
    let entry = settle(&mut executor, key, vec![(probe, target)])
        .await?
        .remove(0);
    if entry == JsonEntry::Unaddressable {
        return Err(fault(ErrorCode::JsonPathUnaddressable));
    }
    Ok(entry)
}

/// 宽度门槛的判定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeysPlan {
    List,
    TooWide { can_force: bool },
}

fn keys_plan(len: u64, force: bool) -> KeysPlan {
    if len <= OBJECT_KEYS_DEFAULT_LIMIT || (force && len <= OBJECT_KEYS_FORCE_LIMIT) {
        KeysPlan::List
    } else {
        KeysPlan::TooWide {
            can_force: len <= OBJECT_KEYS_FORCE_LIMIT,
        }
    }
}

/// 名单取回之后按**过 IPC 的字节数**复核，名单整份序列化后不能超过 `limit`。
///
/// 数量管不住字节（20 万个 1 KB 的名字就是 200 MB），原始字节也管不住载荷：每个名字套着 `RedisText` 的外壳
/// （`{"text":…,"base64":null,"totalBytes":null}`，约 44 字节），非 UTF-8 的名字走 base64（多三分之一），
/// 控制字符在 JSON 里转义成 `\u0001`（6 倍）。所以逐个按 `serde_json` 实际写出的字节数累加 —— Tauri 回给前端的
/// 就是这份 JSON —— 超了就停，不先把整份名单造出来。名字是定位符，不能截断（`text_from_bytes`），只能整份拒绝。
fn listed_names(names: &[Vec<u8>], limit: usize) -> AppResult<Vec<RedisText>> {
    // `[` 加每个名字后面的 `,` 或 `]`
    let mut size = 1;
    let mut listed = Vec::with_capacity(names.len());
    for name in names {
        let text = text_from_bytes(name);
        size += ipc_size(&text) + 1;
        if size > limit {
            return Err(AppError::coded(ErrorCode::JsonKeysTooLarge)
                .arg("limitMib", limit / 1024 / 1024)
                .into());
        }
        listed.push(text);
    }
    Ok(listed)
}

/// 一个值按 `serde_json` 序列化后的字节数，只数不存。
fn ipc_size(value: &impl Serialize) -> usize {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    // 写进计数器不会失败；RedisText 的序列化也不会
    let _ = serde_json::to_writer(&mut count, value);
    count.0
}

/// `JSON.OBJKEYS` 匹配到的那一项 → 名单。valkey-json 与 Dragonfly 对非对象回 `[[]]`（和空对象一样），
/// 所以种类另由同一批的 `JSON.TYPE` 判。被拒或 nil 是 `None`：可能是路径用不了，也可能是 key 在这一批中途
/// 被删了、换了类型，交给调用方复核。
fn read_names(cell: Cell<'_>) -> AppResult<Option<Vec<Vec<u8>>>> {
    match cell {
        Cell::One(redis::Value::Array(names)) => names
            .iter()
            .map(|name| optional_bytes(Some(name)).ok_or_else(|| unexpected("JSON.OBJKEYS", name)))
            .collect::<AppResult<Vec<_>>>()
            .map(Some),
        Cell::One(redis::Value::Nil) => Err(fault(ErrorCode::JsonNodeChanged)),
        Cell::One(other) => Err(unexpected("JSON.OBJKEYS", other)),
        Cell::NoMatch | Cell::Gone => Err(fault(ErrorCode::JsonPathMissing)),
        Cell::Many => Err(fault(ErrorCode::JsonPathUnaddressable)),
        Cell::Rejected | Cell::Nil => Ok(None),
    }
}

/// 对象的字段名单。先按 `OBJLEN` 判宽度，超过默认门槛不发 `OBJKEYS`；`force` 是「仍然列出」。
pub async fn get_object_keys(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    path: &[JsonSegment],
    force: bool,
) -> AppResult<JsonObjectKeys> {
    let key = key.as_ref();
    let (_, target) = target_path(path)?;
    let runtime = session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;

    let mut first = Batch::new(key);
    first.push("JSON.TYPE", key, Some(&target));
    first.push("JSON.OBJLEN", key, Some(&target));
    let reply = first.send(&mut executor, key).await?;
    let len = require_target(
        &mut executor,
        key,
        path_cell(reply.get(1)),
        Some(path_cell(reply.get(2))),
        JsonKind::Object,
    )
    .await?
    .unwrap_or_default();
    if let KeysPlan::TooWide { can_force } = keys_plan(len, force) {
        return Ok(JsonObjectKeys::TooWide { len, can_force });
    }

    let mut second = Batch::new(key);
    second.push("JSON.TYPE", key, Some(&target));
    second.push("JSON.OBJKEYS", key, Some(&target));
    let reply = second.send(&mut executor, key).await?;
    require_target(
        &mut executor,
        key,
        path_cell(reply.get(1)),
        None,
        JsonKind::Object,
    )
    .await?;
    let Some(names) = read_names(path_cell(reply.get(2)))? else {
        return Err(unaddressable_or_gone(&mut executor, key).await);
    };
    let names = listed_names(&names, OBJECT_KEYS_PAYLOAD_LIMIT)?;
    Ok(JsonObjectKeys::Listed {
        len: names.len() as u64,
        names,
    })
}

/// 对象里一窗字段的明细，按名字取，与 `names_base64` 一一对齐。
///
/// **按名字，不按位置**：不把 `OBJKEYS` 与 `JSON.TYPE P.*` 这类通配结果按位置配对 —— 两条命令之间有并发增删，
/// 结果就会错位而且看不出来；要配得准得放进 `MULTI`，只读 ACL 用户没有。
pub async fn get_object_window(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    path: &[JsonSegment],
    names_base64: &[String],
) -> AppResult<Vec<JsonEntry>> {
    let key = key.as_ref();
    let names = decode_names(names_base64)?;
    let (_, parent) = target_path(path)?;
    // 拼不得的名字（`name_quote`）不发命令：拿它拼出的路径可能读到别的字段
    let paths: Vec<Option<Vec<u8>>> = names.iter().map(|name| child_path(&parent, name)).collect();
    let runtime = session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;

    let mut first = Batch::new(key);
    first.push("JSON.TYPE", key, Some(&parent));
    for path in paths.iter().flatten() {
        first.probe(key, path);
    }
    let reply = first.send(&mut executor, key).await?;
    require_target(
        &mut executor,
        key,
        path_cell(reply.get(1)),
        None,
        JsonKind::Object,
    )
    .await?;

    let probes = object_window_probes(reply.get(2..).unwrap_or_default(), paths)?;
    settle(&mut executor, key, probes).await
}

/// 对象一窗第一批里每个名字的四格 → 去向。`paths` 里的 `None` 是没拼路径的名字（首尾空白），没有发命令。
fn object_window_probes(
    cells: &[redis::Value],
    paths: Vec<Option<Vec<u8>>>,
) -> AppResult<Vec<(Probe, Vec<u8>)>> {
    let mut cells = cells.chunks(PROBE_COMMANDS.len());
    let mut probes = Vec::with_capacity(paths.len());
    for path in paths {
        let Some(path) = path else {
            probes.push((Probe::Settled(JsonEntry::Unaddressable), Vec::new()));
            continue;
        };
        let cell = cells.next().unwrap_or_default();
        let probe = classify(
            path_cell(cell.first()),
            path_cell(cell.get(1)),
            path_cell(cell.get(2)),
            path_cell(cell.get(3)),
        )?;
        probes.push((probe, path));
    }
    Ok(probes)
}

/// 数组从 `start` 起 `count` 项的明细。第一批是四条切片 `P[start:start+count]`（开销只和切片长度有关，和位置无关），
/// 第二批按下标 `GET` 标量。数组的定位符就是下标，切片的结果按位置读。
pub async fn get_array_window(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    path: &[JsonSegment],
    start: u64,
    count: u64,
) -> AppResult<JsonArrayWindow> {
    let key = key.as_ref();
    if count > WINDOW_LIMIT as u64 {
        return Err(invalid_window("items", count as usize));
    }
    let (_, parent) = target_path(path)?;
    let end = start.saturating_add(count);
    let runtime = session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;

    let mut first = Batch::new(key);
    first.push("JSON.TYPE", key, Some(&parent));
    first.push("JSON.ARRLEN", key, Some(&parent));
    if count > 0 {
        first.probe(key, &slice_path(&parent, start, end));
    }
    let reply = first.send(&mut executor, key).await?;
    let len = require_target(
        &mut executor,
        key,
        path_cell(reply.get(1)),
        Some(path_cell(reply.get(2))),
        JsonKind::Array,
    )
    .await?
    .unwrap_or_default();
    if count == 0 {
        return Ok(JsonArrayWindow {
            len,
            entries: Vec::new(),
        });
    }

    // 切片的 TYPE 决定这一窗有几项：越界的部分不匹配
    let types = reply.get(3);
    let items = match types {
        Some(redis::Value::Array(items)) => items.len(),
        Some(redis::Value::ServerError(error)) => {
            // key 中途被换成别的类型，这一格也是错误：先复核，再当成服务端不认切片
            confirm_key(&mut executor, key).await?;
            return Err(AppError::from_server_error("JSON.TYPE", error));
        }
        Some(redis::Value::Nil) => return Err(unaddressable_or_gone(&mut executor, key).await),
        Some(other) => return Err(unexpected("JSON.TYPE", other)),
        None => 0,
    };
    let mut probes = Vec::with_capacity(items);
    for (offset, index) in (start..end).take(items).enumerate() {
        let probe = classify(
            slice_cell(types, offset),
            slice_cell(reply.get(4), offset),
            slice_cell(reply.get(5), offset),
            slice_cell(reply.get(6), offset),
        )?;
        probes.push((probe, index_path(&parent, index)));
    }
    Ok(JsonArrayWindow {
        len,
        entries: settle(&mut executor, key, probes).await?,
    })
}

/// 字符串节点的完整值（`ValueRef::Json`），上限 `FULL_VALUE_LIMIT`，截断契约照旧。
///
/// 两批：先确认目标还是字符串，再 `GET`。一条 `GET` 直接发，目标若已被换成一棵大树就会整棵搬回来。
/// JSON 字符串没有范围读取，`GET` 搬回整个值再在本地截 —— 同 Hash 字段与 List 元素的重取，
/// 上限只保护 IPC，不保护网络，所以只服务显式请求。目标已不是字符串报 `redis.json_node_changed`，不回空值。
pub(crate) async fn get_full_string(
    state: &AppState,
    connection_id: &str,
    key_base64: &str,
    path: &[JsonSegment],
) -> AppResult<RedisText> {
    let key = decode_key(key_base64)?;
    let key = key.as_slice();
    let (_, target) = target_path(path)?;
    let runtime = session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;

    let mut first = Batch::new(key);
    first.push("JSON.TYPE", key, Some(&target));
    let reply = first.send(&mut executor, key).await?;
    require_target(
        &mut executor,
        key,
        path_cell(reply.get(1)),
        None,
        JsonKind::String,
    )
    .await?;

    let mut second = Batch::new(key);
    second.push("JSON.GET", key, Some(&target));
    let reply = second.send(&mut executor, key).await?;
    match read_full_string(reply.get(1))? {
        Some(bytes) => Ok(text_from_bytes_limited(&bytes, FULL_VALUE_LIMIT)),
        None => Err(unaddressable_or_gone(&mut executor, key).await),
    }
}

/// 完整值那条 `GET` 的回复 → 字符串的字节。路径被拒是 `None`（交给调用方分辨是不是 key 没了）。
fn read_full_string(cell: Option<&redis::Value>) -> AppResult<Option<Vec<u8>>> {
    let reply = match cell {
        None | Some(redis::Value::ServerError(_)) | Some(redis::Value::Nil) => return Ok(None),
        Some(reply) => reply,
    };
    let bytes = optional_bytes(Some(reply)).ok_or_else(|| unexpected("JSON.GET", reply))?;
    let matches = split_matches(&bytes).ok_or_else(|| unexpected("JSON.GET", reply))?;
    match matches.as_slice() {
        [] => Err(fault(ErrorCode::JsonPathMissing)),
        [only] => match literal(only).ok_or_else(|| unexpected("JSON.GET", reply))? {
            Literal::String(bytes) => Ok(Some(bytes)),
            // Dragonfly 的大整数第一批 TYPE 说 string，GET 回来是数字：它不是字符串
            _ => Err(fault(ErrorCode::JsonNodeChanged)),
        },
        _ => Ok(None),
    }
}

/* ── 文本 ─────────────────────────────────────────────── */

/// 以单个路径为目标、不管种类的请求（文本）：目标在就行。
fn check_node(type_cell: Cell<'_>) -> AppResult<Target> {
    match type_cell {
        Cell::One(found) if single_path_match(Some(found)) != Some(&redis::Value::Nil) => {
            Ok(Target::Found(None))
        }
        Cell::NoMatch | Cell::Gone => Err(fault(ErrorCode::JsonPathMissing)),
        Cell::Many => Err(fault(ErrorCode::JsonPathUnaddressable)),
        // 被拒、nil、RESP3 的 [nil]：路径用不了，或 key 中途没了，要复核
        _ => Ok(Target::Doubtful),
    }
}

/// 节点「以文本打开 / 编辑」的预检。打开 key 时根的预检在 `KeyMeta.json.text`，口径相同（`JsonTextBudget::from_memory`）。
///
/// 根用 `MEMORY USAGE`，与元信息是同一个数；子树用 `JSON.DEBUG MEMORY key P`。两者都只是估计，拿不到读成空：
/// 被 ACL 挡掉（这一格的 NOPERM 不让请求失败）、改名、出错、回 0（Dragonfly 对标量回 0）。
/// 路径不在、被拒、key 变了的口径同读路径。
pub async fn get_text_budget(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    path: &[JsonSegment],
) -> AppResult<JsonTextBudget> {
    let key = key.as_ref();
    let (segments, target) = target_path(path)?;
    let runtime = session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;

    let mut batch = Batch::new(key);
    batch.push("JSON.TYPE", key, Some(&target));
    if segments.is_empty() {
        batch.push_optional("MEMORY", &[b"USAGE", key], None);
    } else {
        batch.push_optional("JSON.DEBUG", &[b"MEMORY", key], Some(&target));
    }
    let reply = batch.send(&mut executor, key).await?;
    if check_node(path_cell(reply.get(1)))? == Target::Doubtful {
        return Err(unaddressable_or_gone(&mut executor, key).await);
    }
    // MEMORY USAGE 是裸整数，JSON.DEBUG MEMORY 是 `[n]`
    let memory = optional_value::<u64>(single_path_match(reply.get(2)));
    Ok(JsonTextBudget::from_memory(memory))
}

fn text_too_large() -> AppError {
    AppError::coded(ErrorCode::JsonTextTooLarge)
        .arg("limitMib", FULL_VALUE_LIMIT / 1024 / 1024)
        .into()
}

/// 节点的 JSON 原文：`JSON.GET key P` 回的 `[…]` 里唯一那一项，服务端的紧凑形式，不经任何转换。
///
/// **不截断**：截断的 JSON 不是 JSON，没有「显示前 N」的意义。超过 `FULL_VALUE_LIMIT` 报 `redis.json_text_too_large`，
/// 不发给前端——这是权威的一道，预检（`get_text_budget`）的内存估计和文本大小只是近似关系。
/// 含非 UTF-8 的字符串（valkey-json）时给 base64。
pub async fn get_text(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    path: &[JsonSegment],
) -> AppResult<RedisText> {
    let key = key.as_ref();
    let (_, target) = target_path(path)?;
    let runtime = session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;

    let mut batch = Batch::new(key);
    batch.push("JSON.GET", key, Some(&target));
    let reply = batch.send(&mut executor, key).await?;
    match read_text(reply.get(1))? {
        Some(text) => Ok(text_from_bytes(&text)),
        None => Err(unaddressable_or_gone(&mut executor, key).await),
    }
}

/// `JSON.GET key P` 的回复 → 唯一匹配的原文。被拒、nil 是 `None`（路径用不了或 key 没了，交给调用方复核）。
fn read_text(cell: Option<&redis::Value>) -> AppResult<Option<Vec<u8>>> {
    let reply = match cell {
        None | Some(redis::Value::ServerError(_)) | Some(redis::Value::Nil) => return Ok(None),
        Some(reply) => reply,
    };
    let bytes = optional_bytes(Some(reply)).ok_or_else(|| unexpected("JSON.GET", reply))?;
    let matches = split_matches(&bytes).ok_or_else(|| unexpected("JSON.GET", reply))?;
    match matches.as_slice() {
        [] => Err(fault(ErrorCode::JsonPathMissing)),
        [only] if only.len() > FULL_VALUE_LIMIT => Err(text_too_large()),
        [only] => Ok(Some(only.to_vec())),
        _ => Err(fault(ErrorCode::JsonPathUnaddressable)),
    }
}

/* ── 查询 ─────────────────────────────────────────────── */

/// 用户手输的 JSONPath 查询：`JSON.GET key <jsonPath>`，路径**原样**作为一个参数发出，不改写、不拦截——
/// 和 `json_path` 拼的路径是两回事，同 `escapeGlob`「程序拼的转义，用户输的原样」。
///
/// 结果就是服务端回的原文，不解析、不重排：`$` 开头的路径回「每个匹配一项」的数组，旧式路径（`.a`）回值本身。
/// RedisJSON 不返回每个匹配项的路径，结果对不回树上的节点，所以只读；它是一份展示用的文本，超过 `FULL_VALUE_LIMIT`
/// 就截断（`totalBytes` 非空），非 UTF-8 给 base64。同「加载完整值」，上限只保护 IPC、不保护网络。
///
/// 空串不发：它在 RedisJSON 上是语法错误，在 valkey-json 与 Dragonfly 上却是整份文档，各家意思不同，报 `redis.invalid_command`。
/// 服务端以错误拒绝（语法错误、旧式路径不存在……）报 `redis.command_failed`，`detail` 是服务端原文。
pub async fn query(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    json_path: &str,
) -> AppResult<RedisText> {
    let key = key.as_ref();
    check_query(json_path)?;
    let runtime = session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;
    let mut batch = Batch::new(key);
    batch.push("JSON.GET", key, Some(json_path.as_bytes()));
    let reply = batch.send(&mut executor, key).await?;
    query_result(reply.get(1))
}

fn check_query(json_path: &str) -> AppResult<()> {
    if json_path.is_empty() {
        return Err(AppError::InvalidCommand(
            "The JSONPath query is empty".into(),
        ));
    }
    Ok(())
}

/// 查询那一格 → 展示用的文本。服务端的错误原样进 `detail`（权限拒绝照常是 `PermissionDenied`）；
/// nil 是 key 在 `TYPE key` 之后没了。
fn query_result(cell: Option<&redis::Value>) -> AppResult<RedisText> {
    match cell {
        Some(redis::Value::ServerError(error)) => {
            Err(AppError::from_server_error("JSON.GET", error))
        }
        None | Some(redis::Value::Nil) => Err(fault(ErrorCode::JsonKeyChanged)),
        Some(reply) => optional_bytes(Some(reply))
            .map(|bytes| text_from_bytes_limited(&bytes, FULL_VALUE_LIMIT))
            .ok_or_else(|| unexpected("JSON.GET", reply)),
    }
}

/* ── 写 ───────────────────────────────────────────────── */

/// 根路径整份写回。**一律走这段脚本，不按实现区分**：valkey-json 与 Dragonfly 的根路径 `JSON.SET` 会清掉 key 的 TTL，
/// Dragonfly 还会把一个 STRING 直接覆盖成 JSON；脚本在四家上都对，按实现判断只会多一份要维护的登记。
///
/// `TYPE` 必须是 `ReJSON-RL`（key 不在了是 `none`），否则回 0、什么都不写；再 `PTTL` → `JSON.SET $` → 原来有 TTL
/// 就 `PEXPIRE` 写回。脚本里 `TYPE` 回的是状态回复（Lua 里是 `{ok = …}` 表），两种形状都接住。
///
/// 写回的条件是 `ttl >= 0` 而不是 `> 0`：`PTTL` 回 0 是「还没过期，剩不到 1 毫秒」，这时不写回，清掉 TTL 的实现上
/// key 就变成永不过期了；`PEXPIRE key 0` 等于按时过期。`-1`（没有 TTL）不写。
const ROOT_WRITE_SCRIPT: &str = r#"
local kind = redis.call('TYPE', KEYS[1])
if type(kind) == 'table' then kind = kind.ok end
if kind ~= 'ReJSON-RL' then return 0 end
local ttl = redis.call('PTTL', KEYS[1])
redis.call('JSON.SET', KEYS[1], '$', ARGV[1])
if ttl >= 0 then redis.call('PEXPIRE', KEYS[1], ttl) end
return 1
"#;

/// 写一个节点。`path` 为空是整份写回根路径（`ROOT_WRITE_SCRIPT`）；其余是 `JSON.SET key P v XX`——
/// 子路径写四家都保留 key 的 TTL（实测），直接发，不用脚本。
///
/// 值先过 `json_input::encode`：JSON 文本校验后原样发送，不重新序列化。没写进去（nil、错误）时回读判因，
/// 见 `explain_write_failure`。只读会话由 `writable_runtime` 拦。
pub async fn set_value(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    path: &[JsonSegment],
    input: &JsonInput,
) -> AppResult<()> {
    let key = key.as_ref();
    let (segments, target) = target_path(path)?;
    let value = json_input::encode(input)?;
    let runtime = writable_runtime(state, connection_id, "JSON.SET").await?;
    let Some((_, ancestors)) = segments.split_last() else {
        return write_root(state, connection_id, &runtime, key, &value).await;
    };
    // 目标拼得出来，它的每一级祖先也拼得出来
    let parent = json_path(ancestors).ok_or_else(|| fault(ErrorCode::JsonPathUnaddressable))?;
    let mut command = redis::cmd("JSON.SET");
    command.arg(key).arg(&target).arg(&value).arg("XX");
    let mut executor = runtime.executor.lock().await;
    write_with_readback(
        &mut executor,
        key,
        command,
        Written::Ok,
        &[(&parent, Expect::Exists), (&target, Expect::Exists)],
    )
    .await
}

/// 在对象 `path` 下新增字段 `name`：`JSON.SET key P['name'] v NX`。名字已被占用时服务端回 nil，
/// 回读判成 `redis.json_path_exists`，绝不覆盖。名字与读写同一份拼法（`json_path`），拼不得就什么都不发。
pub async fn add_field(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    path: &[JsonSegment],
    name_base64: &str,
    input: &JsonInput,
) -> AppResult<()> {
    let key = key.as_ref();
    let (_, parent) = target_path(path)?;
    let name = general_purpose::STANDARD
        .decode(name_base64)
        .map_err(|error| {
            AppError::InvalidCommand(format!("Invalid base64 JSON field name: {error}"))
        })?;
    if !creatable(&name) {
        return Err(fault(ErrorCode::JsonPathUnaddressable));
    }
    let target =
        child_path(&parent, &name).ok_or_else(|| fault(ErrorCode::JsonPathUnaddressable))?;
    let value = json_input::encode(input)?;
    let runtime = writable_runtime(state, connection_id, "JSON.SET").await?;
    let mut command = redis::cmd("JSON.SET");
    command.arg(key).arg(&target).arg(&value).arg("NX");
    let mut executor = runtime.executor.lock().await;
    write_with_readback(
        &mut executor,
        key,
        command,
        Written::Ok,
        &[
            (&parent, Expect::Kind(JsonKind::Object)),
            (&target, Expect::Absent),
        ],
    )
    .await
}

/// 这个名字能按路径**新建**。含 `/` 或 `~` 的不能：valkey-json 新建成员时把名字当 JSON Pointer 解释——
/// `$['x/y']` 建出 `{"x":{"y":…}}`、`$['~1']` 建出 `"/"`、`$['~']` 回 OK 却什么都没写，还会改掉已有的同名字段，都不报错。
/// 修改、删除、读取已有的这种字段四家都对（实测），只有新建不行。规则对四家一样，不按实现区分；
/// 这类字段经父节点的文本新增。
fn creatable(name: &[u8]) -> bool {
    !name.iter().any(|byte| matches!(byte, b'/' | b'~'))
}

/// IPC 上的数组下标（JS 的 number）→ `i64`。不是整数、超出 i64 是 `redis.invalid_command`；负数由调用方拒绝。
pub fn array_index(index: &serde_json::Number) -> AppResult<i64> {
    index
        .as_i64()
        .ok_or_else(|| AppError::InvalidCommand(format!("Invalid JSON array index: {index}")))
}

/// 在数组 `path` 的下标 `index` 前插入（`JSON.ARRINSERT key P index v`）；`index` 为 `None` 是追加到末尾
/// （`JSON.ARRAPPEND key P v`）。写进去回 `[新长度]`。下标只收 `0 ≤ index`：服务端把负数当成从末尾数，
/// 那不是界面上的「在这一项之前」。下标越过末尾（别处把数组改短了）各家都报错，回读判不出原因，报 `json_not_written`。
pub async fn insert_array_item(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    path: &[JsonSegment],
    index: Option<i64>,
    input: &JsonInput,
) -> AppResult<()> {
    let key = key.as_ref();
    if index.is_some_and(|index| index < 0) {
        return Err(AppError::InvalidCommand(format!(
            "JSON array index must not be negative: {index:?}"
        )));
    }
    let (_, target) = target_path(path)?;
    let value = json_input::encode(input)?;
    let command_name = if index.is_some() {
        "JSON.ARRINSERT"
    } else {
        "JSON.ARRAPPEND"
    };
    let runtime = writable_runtime(state, connection_id, command_name).await?;
    let mut command = redis::cmd(command_name);
    command.arg(key).arg(&target);
    if let Some(index) = index {
        command.arg(index);
    }
    command.arg(&value);
    let mut executor = runtime.executor.lock().await;
    write_with_readback(
        &mut executor,
        key,
        command,
        Written::ArrayLength,
        &[(&target, Expect::Kind(JsonKind::Array))],
    )
    .await
}

/// 删除一个节点：`JSON.DEL key P`，删掉了回删除数，没有回 0。**不删根**（`path` 为空）：删根就是删 key，
/// 走现有的删除入口，报 `redis.invalid_command`。
pub async fn delete_node(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    path: &[JsonSegment],
) -> AppResult<()> {
    let key = key.as_ref();
    let (segments, target) = target_path(path)?;
    let Some((_, ancestors)) = segments.split_last() else {
        return Err(AppError::InvalidCommand(
            "Deleting the JSON root deletes the key; use redis_delete_keys".into(),
        ));
    };
    let parent = json_path(ancestors).ok_or_else(|| fault(ErrorCode::JsonPathUnaddressable))?;
    let runtime = writable_runtime(state, connection_id, "JSON.DEL").await?;
    let mut command = redis::cmd("JSON.DEL");
    command.arg(key).arg(&target);
    let mut executor = runtime.executor.lock().await;
    write_with_readback(
        &mut executor,
        key,
        command,
        Written::Count,
        &[(&parent, Expect::Exists), (&target, Expect::Exists)],
    )
    .await
}

/// 什么样的回复算写进去了。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Written {
    /// `OK`（`JSON.SET`）；不满足 `NX` / `XX` 是 nil
    Ok,
    /// `[新长度]`（`JSON.ARRINSERT` / `ARRAPPEND`）；不是数组是 `[nil]`，路径不在是 `[]`
    ArrayLength,
    /// 删除数大于 0（`JSON.DEL`）；没有可删的是 0
    Count,
}

/// 发一条写命令；没写进去就回读判因（`explain_write_failure`）。子路径写不用脚本：四家都保留 key 的 TTL（实测）。
///
/// 走 pipeline（开了 ignore_errors）：服务端的错误回复是那一格，与断线、超时分得开——后者结果不明，
/// 原样报 `redis.command_failed`，不当成「没写进去」。
async fn write_with_readback(
    executor: &mut RedisExecutor,
    key: &[u8],
    command: redis::Cmd,
    written: Written,
    checks: &[(&[u8], Expect)],
) -> AppResult<()> {
    let name = command_name(&command);
    let mut write = redis::pipe();
    write.add_command(command);
    let reply = executor
        .query_pipeline_raw(write, PipelineTarget::Key(key))
        .await?;
    match write_outcome(reply.first(), &name, written)? {
        None => Ok(()),
        Some(detail) => Err(explain_write_failure(executor, key, checks, detail).await),
    }
}

/// 写命令那一格：写进去了是 `None`；没有是 `Some(原始回复)`。`NOPERM` 直接是权限错误，不回读。
fn write_outcome(
    cell: Option<&redis::Value>,
    command: &str,
    written: Written,
) -> AppResult<Option<String>> {
    let Some(reply) = cell else {
        return Ok(Some("(no reply)".into()));
    };
    if let redis::Value::ServerError(error) = reply {
        if error.kind() == Some(redis::ServerErrorKind::NoPerm) {
            return Err(AppError::from_server_error(command, error));
        }
        return Ok(Some(error.to_string()));
    }
    let done = match written {
        Written::Ok => match reply {
            redis::Value::Okay => true,
            redis::Value::SimpleString(text) => text == "OK",
            _ => false,
        },
        Written::ArrayLength => {
            matches!(reply, redis::Value::Array(items) if matches!(items.as_slice(), [redis::Value::Int(_)]))
        }
        Written::Count => matches!(reply, redis::Value::Int(count) if *count > 0),
    };
    Ok((!done).then(|| describe(reply)))
}

/// 一格回复的原文，放进 `detail`。
fn describe(value: &redis::Value) -> String {
    match value {
        redis::Value::Nil => "(nil)".into(),
        redis::Value::Int(number) => number.to_string(),
        redis::Value::Okay => "OK".into(),
        redis::Value::SimpleString(text) => text.clone(),
        redis::Value::BulkString(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        redis::Value::ServerError(error) => error.to_string(),
        redis::Value::Array(items) => format!(
            "[{}]",
            items.iter().map(describe).collect::<Vec<_>>().join(", ")
        ),
        other => format!("{other:?}"),
    }
}

async fn write_root(
    state: &AppState,
    connection_id: &str,
    runtime: &RedisSessionRuntime,
    key: &[u8],
    value: &[u8],
) -> AppResult<()> {
    // 脚本不可用就拒绝，口径同 redis.string_keep_ttl_unavailable：绝不退回裸的根路径 JSON.SET
    let scripting = runtime.capability(CapabilityId::Scripting);
    if !scripting.usable {
        return Err(keep_ttl_refusal(
            ErrorCode::JsonRootWriteUnavailable,
            scripting,
        ));
    }
    let mut executor = runtime.executor.lock().await;
    let mut write = redis::pipe();
    write
        .cmd("EVAL")
        .arg(ROOT_WRITE_SCRIPT)
        .arg(1)
        .arg(key)
        .arg(value);
    let reply = executor
        .query_pipeline_raw(write, PipelineTarget::Key(key))
        .await?;
    let result = match reply.first() {
        Some(redis::Value::ServerError(error)) => Err(AppError::from_server_error("EVAL", error)),
        Some(reply) => Ok(reply.clone()),
        None => Err(AppError::RedisCommandFailed(
            "EVAL returned no reply".into(),
        )),
    };
    root_write_outcome(capabilities::guard(
        state,
        connection_id,
        runtime,
        CapabilityId::Scripting,
        result,
    ))
}

/// 根路径写回脚本的结果 → 结论。
fn root_write_outcome(result: AppResult<redis::Value>) -> AppResult<()> {
    match result {
        Ok(redis::Value::Int(1)) => Ok(()),
        // key 不在了或已不是 JSON：什么都没写
        Ok(redis::Value::Int(0)) => Err(fault(ErrorCode::JsonKeyChanged)),
        Ok(other) => Err(unexpected("EVAL", &other)),
        // 服务端的错误回复（不是断线：那会在 pipeline 层就失败）：脚本已经确认过 key，是 JSON.SET 拒绝了这个值
        // （各家的嵌套深度等限制），原样带上服务端的话
        Err(AppError::RedisCommandFailed(detail)) => Err(not_written(detail)),
        Err(other) => Err(other),
    }
}

fn not_written(detail: String) -> AppError {
    AppError::coded(ErrorCode::JsonNotWritten)
        .detail(detail)
        .into()
}

/// 回读时对一条路径的要求。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Expect {
    /// 还在（修改与删除的目标、父节点）
    Exists,
    /// 还在，而且是这个种类（新增字段的父节点是对象，插入的目标是数组）
    Kind(JsonKind),
    /// 不在（新增字段的名字）
    Absent,
}

/// 写入没有生效（nil、0、`[nil]`、不是权限的错误）之后回读判因。**只用来措辞**：不重试，也不解析各家的错误文本——
/// 同一种原因各家的回复五花八门（父节点不在时 `JSON.SET … NX`：RedisJSON 回 nil，valkey-json 回 `NONEXISTENT …`，
/// Dragonfly 回 `ERR syntax error`）。
///
/// 一批：`TYPE key`，加上 `checks` 每条路径的 `JSON.TYPE`，结论见 `write_failure`。判据不认识具体的写命令：
/// 调用方把这次写入对各条路径的要求传进来。
pub(crate) async fn explain_write_failure(
    executor: &mut RedisExecutor,
    key: &[u8],
    checks: &[(&[u8], Expect)],
    detail: String,
) -> AppError {
    let mut batch = Batch::new(key);
    for (path, _) in checks {
        batch.push("JSON.TYPE", key, Some(path));
    }
    match batch.send(executor, key).await {
        // key 不在了或不是 JSON：json_key_changed
        Err(error) => error,
        Ok(reply) => {
            let cells: Vec<(Cell<'_>, Expect)> = reply
                .iter()
                .skip(1)
                .zip(checks)
                .map(|(cell, (_, expect))| (path_cell(Some(cell)), *expect))
                .collect();
            write_failure(&cells, detail)
        }
    }
}

/// 回读的 `JSON.TYPE` 各格（`TYPE key` 已由 `Batch::send` 判过）与对它们的要求 → 没写进去的原因，依次：
///
/// 1. 有一条路径被拒（Dragonfly 的错误、valkey-json 的 nil）→ `json_path_unaddressable`；
/// 2. 要求还在的不在了 → `json_path_missing`；
/// 3. 要求是某个种类的换了种类 → `json_node_changed`；
/// 4. 要求不在的在 → `json_path_exists`；
/// 5. 都对得上 → `json_not_written`，`detail` 是写命令的原始回复（例如插入的下标越过了末尾、写进去的值超过了服务端的嵌套深度限制）。
fn write_failure(cells: &[(Cell<'_>, Expect)], detail: String) -> AppError {
    if cells
        .iter()
        .any(|(cell, _)| matches!(cell, Cell::Rejected | Cell::Nil | Cell::Many))
    {
        return fault(ErrorCode::JsonPathUnaddressable);
    }
    if cells.iter().any(|(cell, expect)| {
        matches!(cell, Cell::NoMatch | Cell::Gone) && *expect != Expect::Absent
    }) {
        return fault(ErrorCode::JsonPathMissing);
    }
    if cells.iter().any(|(cell, expect)| match (cell, expect) {
        (Cell::One(found), Expect::Kind(kind)) => kind_of(found).ok().flatten() != Some(*kind),
        _ => false,
    }) {
        return fault(ErrorCode::JsonNodeChanged);
    }
    if cells
        .iter()
        .any(|(cell, expect)| matches!(cell, Cell::One(_)) && *expect == Expect::Absent)
    {
        return fault(ErrorCode::JsonPathExists);
    }
    not_written(detail)
}

#[cfg(test)]
mod tests {
    use super::*;
    use redis::Value;

    fn name(text: &str) -> Segment {
        Segment::Name(text.as_bytes().to_vec())
    }

    fn path_text(path: &[Segment]) -> Option<Vec<u8>> {
        json_path(path)
    }

    fn error(line: &str) -> Value {
        redis::parse_redis_value(format!("-{line}\r\n").as_bytes()).unwrap()
    }

    fn bulk(text: &str) -> Value {
        Value::BulkString(text.as_bytes().to_vec())
    }

    fn one(value: Value) -> Value {
        Value::Array(vec![value])
    }

    fn code(result: AppResult<impl std::fmt::Debug>) -> String {
        result.unwrap_err().payload().code
    }

    /* 路径拼接 */

    #[test]
    fn names_are_quoted_without_any_escaping() {
        let cases: &[(&str, &str)] = &[
            ("plain", "$['plain']"),
            ("sp ace", "$['sp ace']"),
            ("tab\tin", "$['tab\tin']"),
            ("nl\nin", "$['nl\nin']"),
            ("dq\"", "$['dq\"']"),
            ("br[]", "$['br[]']"),
            (", : $ * @ / ( ) ?", "$[', : $ * @ / ( ) ?']"),
            ("", "$['']"),
            ("123", "$['123']"),
            ("中文", "$['中文']"),
            ("😀", "$['😀']"),
            ("nul\0", "$['nul\0']"),
            ("del\x7f", "$['del\x7f']"),
            ("a.b", "$['a.b']"),
            // 有单引号：换成双引号，照样不转义
            ("sq'", "$[\"sq'\"]"),
            ("it's 中文", "$[\"it's 中文\"]"),
            ("'", "$[\"'\"]"),
            ("a'\x7fb", "$[\"a'\x7fb\"]"),
        ];
        for (input, expected) in cases {
            assert_eq!(
                path_text(&[name(input)]).as_deref(),
                Some(expected.as_bytes()),
                "{input:?}"
            );
        }
    }

    /// 拼不得的名字：转义符本身（两种引号里都是），两种引号都有，单引号加控制字符（valkey-json 把双引号串按 JSON 解释）。
    #[test]
    fn names_that_need_escaping_are_not_built() {
        for input in [
            "bs\\", "a\\b", "\\'", "\\", "sq'\"dq", "'\"", "a'\x01b", "a'\nb", "'\0", "a'\x1fb",
            " lead", "trail ",
        ] {
            assert_eq!(path_text(&[name(input)]), None, "{input:?}");
            // 祖先拼不得，整条路径都拼不得
            assert_eq!(path_text(&[name(input), name("ok")]), None, "{input:?}");
            assert_eq!(path_text(&[name("ok"), name(input)]), None, "{input:?}");
        }
        assert_eq!(
            code(target_path(&[JsonSegment::Name {
                name: general_purpose::STANDARD.encode("bs\\")
            }])),
            "redis.json_path_unaddressable"
        );
    }

    #[test]
    fn non_utf8_names_are_sent_as_raw_bytes() {
        assert_eq!(
            path_text(&[Segment::Name(vec![b'k', 0xff, 0xfe])]).as_deref(),
            Some(&b"$['k\xff\xfe']"[..])
        );
        // valkey-json 上实测：双引号里的非 UTF-8 字节读写都对
        assert_eq!(
            path_text(&[Segment::Name(vec![b'k', 0xff, b'\'', 0xfe])]).as_deref(),
            Some(&b"$[\"k\xff'\xfe\"]"[..])
        );
    }

    #[test]
    fn indexes_slices_and_the_root() {
        assert_eq!(path_text(&[]).as_deref(), Some(&b"$"[..]));
        assert_eq!(
            path_text(&[name("a"), Segment::Index(0), name("b'"), Segment::Index(12)]).as_deref(),
            Some(&b"$['a'][0][\"b'\"][12]"[..])
        );
        assert_eq!(slice_path(b"$['a']", 10, 20), b"$['a'][10:20]");
        assert_eq!(index_path(b"$", 7), b"$[7]");
        assert_eq!(
            child_path(b"$[1]", b"x").as_deref(),
            Some(&b"$[1]['x']"[..])
        );
        assert_eq!(child_path(b"$", b"x\\"), None);
    }

    #[test]
    fn segments_deserialize_from_the_ipc_shape() {
        let path: Vec<JsonSegment> =
            serde_json::from_value(serde_json::json!([{ "name": "YQ==" }, { "index": 3 }]))
                .unwrap();
        assert_eq!(
            path,
            vec![
                JsonSegment::Name {
                    name: "YQ==".into()
                },
                JsonSegment::Index { index: 3 }
            ]
        );
        assert_eq!(
            decode_path(&path).unwrap(),
            vec![name("a"), Segment::Index(3)]
        );
        let bad = [JsonSegment::Name {
            name: "not base64!".into(),
        }];
        assert_eq!(code(decode_path(&bad)), "redis.invalid_command");
    }

    /* 显示路径 */

    #[test]
    fn display_paths_use_dots_for_identifiers_and_brackets_otherwise() {
        assert_eq!(display(&[]), "$");
        assert_eq!(
            display(&[name("store"), name("book_2"), Segment::Index(3), name("_x")]),
            "$.store.book_2[3]._x"
        );
        assert_eq!(
            display(&[name("a.b"), name("1a"), name(""), name("中文"), name("a-b")]),
            "$['a.b']['1a']['']['中文']['a-b']"
        );
        assert_eq!(
            display(&[name("it's"), name("c:\\")]),
            r"$['it\'s']['c:\\']"
        );
        assert_eq!(
            display(&[Segment::Name(vec![b'a', 0xff])]),
            "$['a\u{fffd}']"
        );
    }

    /* 首尾空白 */

    #[test]
    fn names_with_edge_whitespace_are_not_used_to_build_paths() {
        for risky in [
            " ab",
            "ab ",
            "  ",
            "\tab",
            "ab\n",
            "\rab",
            "\u{a0}ab",
            "ab\u{3000}",
            "\u{2003}x",
            "x\u{85}",
        ] {
            assert!(trimmed_by_parsers(risky.as_bytes()), "{risky:?}");
        }
        for fine in [
            "ab",
            "a b",
            "a\tb",
            "",
            "\u{200b}ab",
            "\u{feff}ab",
            "中文",
            "@type",
            "😀",
        ] {
            assert!(!trimmed_by_parsers(fine.as_bytes()), "{fine:?}");
        }
        // 非 UTF-8 的名字照样看首尾那个字符
        assert!(trimmed_by_parsers(&[0xff, b'a', b' ']));
        assert!(!trimmed_by_parsers(&[0xff, b'a', 0xfe]));
        assert_eq!(path_text(&[name("ok"), name(" lead")]), None);
        assert!(path_text(&[name("ok"), Segment::Index(0)]).is_some());
        assert_eq!(
            code(target_path(&[JsonSegment::Name {
                name: general_purpose::STANDARD.encode(" lead")
            }])),
            "redis.json_path_unaddressable"
        );
    }

    /* 值的原文 */

    #[test]
    fn get_replies_split_into_verbatim_literals() {
        let reply = br#"[1,"two",{"x":[1,"]"]},[1,2],null,true,1.0,-0.0,123456789012345678901234567890,1.2345678901234568e29,"a\"],b"]"#;
        let items = split_matches(reply).unwrap();
        let items: Vec<&str> = items
            .iter()
            .map(|item| std::str::from_utf8(item).unwrap())
            .collect();
        assert_eq!(
            items,
            [
                "1",
                r#""two""#,
                r#"{"x":[1,"]"]}"#,
                "[1,2]",
                "null",
                "true",
                "1.0",
                "-0.0",
                "123456789012345678901234567890",
                "1.2345678901234568e29",
                r#""a\"],b""#
            ]
        );
        assert_eq!(split_matches(b"[]").unwrap(), Vec::<&[u8]>::new());
        assert_eq!(
            split_matches(b"[\n  \"x\"\n]").unwrap(),
            vec![&b"\"x\""[..]]
        );
        assert!(split_matches(b"not json").is_none());
        assert!(split_matches(b"{\"a\":1}").is_none());
    }

    #[test]
    fn non_utf8_strings_split_and_keep_their_bytes() {
        // valkey-json 原样回非 UTF-8 的字节
        let reply = b"[\"a\xff\xfeb\",\"\xe4\xb8\",2]";
        let items = split_matches(reply).unwrap();
        assert_eq!(
            items,
            vec![&b"\"a\xff\xfeb\""[..], &b"\"\xe4\xb8\""[..], &b"2"[..]]
        );
        assert_eq!(
            literal(items[0]),
            Some(Literal::String(b"a\xff\xfeb".to_vec()))
        );
        // 非法字节在结构位置上：不是 JSON
        assert!(split_matches(b"[1,\xff]").is_none());
    }

    #[test]
    fn literals_keep_number_text_and_classify_by_first_byte() {
        for number in [
            "0",
            "-0.0",
            "1.0",
            "1E5",
            "123456789012345678901234567890",
            "-9223372036854775808",
        ] {
            assert_eq!(
                literal(number.as_bytes()),
                Some(Literal::Number(number.into()))
            );
        }
        assert_eq!(literal(b"true"), Some(Literal::Boolean(true)));
        assert_eq!(literal(b"false"), Some(Literal::Boolean(false)));
        assert_eq!(literal(b"null"), Some(Literal::Null));
        assert_eq!(literal(b"{}"), Some(Literal::Container));
        assert_eq!(literal(b"[1]"), Some(Literal::Container));
        assert_eq!(literal(b"nul"), None);
        assert_eq!(literal(b""), None);
    }

    #[test]
    fn strings_decode_every_json_escape_to_bytes() {
        let decode = |raw: &str| decode_string(raw.as_bytes());
        assert_eq!(
            decode(r#""a\u0001b\u001F\t\n\r\b\f\"\\\/""#).unwrap(),
            b"a\x01b\x1f\t\n\r\x08\x0c\"\\/"
        );
        assert_eq!(
            decode(r#""\u4e2d\ud83d\ude00""#).unwrap(),
            "中😀".as_bytes()
        );
        assert_eq!(decode("\"\u{4e2d}\x7f\"").unwrap(), "中\x7f".as_bytes());
        assert_eq!(decode(r#""\u007F""#).unwrap(), b"\x7f");
        // 落单的代理项：三字节，不是合法 UTF-8
        let lone = decode(r#""\ud800x""#).unwrap();
        assert_eq!(lone, b"\xed\xa0\x80x");
        assert!(std::str::from_utf8(&lone).is_err());
        assert_eq!(decode(r#""\x""#), None);
        assert_eq!(decode(r#""\u12""#), None);
        assert_eq!(decode("noquotes"), None);
    }

    #[test]
    fn string_values_become_redis_text() {
        assert_eq!(
            string_value("中文".as_bytes()),
            JsonValue::String {
                bytes: 6,
                value: Some(RedisText {
                    text: Some("中文".into()),
                    base64: None,
                    total_bytes: None
                })
            }
        );
        let JsonValue::String { bytes, value } = string_value(b"a\xff\xfeb") else {
            panic!("a string");
        };
        assert_eq!(bytes, 4);
        let value = value.unwrap();
        assert_eq!(value.text, None);
        assert_eq!(value.base64.as_deref(), Some("Yf/+Yg=="));
        // 两批之间被写大了：照样不带值
        let big = vec![b'x'; MEMBER_VALUE_LIMIT + 1];
        assert_eq!(
            string_value(&big),
            JsonValue::String {
                bytes: big.len() as u64,
                value: None
            }
        );
    }

    /* 门槛 */

    #[test]
    fn object_width_thresholds() {
        assert_eq!(keys_plan(0, false), KeysPlan::List);
        assert_eq!(keys_plan(50_000, false), KeysPlan::List);
        assert_eq!(
            keys_plan(50_001, false),
            KeysPlan::TooWide { can_force: true }
        );
        assert_eq!(keys_plan(50_001, true), KeysPlan::List);
        assert_eq!(keys_plan(200_000, true), KeysPlan::List);
        assert_eq!(
            keys_plan(200_000, false),
            KeysPlan::TooWide { can_force: true }
        );
        assert_eq!(
            keys_plan(200_001, false),
            KeysPlan::TooWide { can_force: false }
        );
        assert_eq!(
            keys_plan(200_001, true),
            KeysPlan::TooWide { can_force: false }
        );
    }

    #[test]
    fn ipc_size_counts_the_serialized_redis_text() {
        let a = text_from_bytes(b"a");
        assert_eq!(ipc_size(&a), serde_json::to_vec(&a).unwrap().len());
        assert_eq!(
            ipc_size(&a),
            r#"{"text":"a","base64":null,"totalBytes":null}"#.len()
        );
        // 控制字符转义成 \u0001：6 倍
        assert_eq!(
            ipc_size(&text_from_bytes(&[1; 100])) - ipc_size(&text_from_bytes(b"")),
            600
        );
        // 非 UTF-8 走 base64：多三分之一
        assert_eq!(
            ipc_size(&text_from_bytes(&[0xff; 300])),
            r#"{"text":null,"base64":"","totalBytes":null}"#.len() + 400
        );
    }

    #[test]
    fn name_lists_are_limited_by_their_ipc_payload_not_their_raw_bytes() {
        let limit = 10_000;
        // 原始字节一样多：普通名字放得下……
        let plain = vec![vec![b'x'; 1_000]; 3];
        let listed = listed_names(&plain, limit).unwrap();
        assert_eq!(listed.len(), 3);
        assert_eq!(listed[0], text_from_bytes(&plain[0]));
        // ……控制字符转义后 6 倍，放不下
        let control = vec![vec![1u8; 1_000]; 3];
        let error = listed_names(&control, limit).unwrap_err().payload();
        assert_eq!(error.code, "redis.json_keys_too_large");
        // 非 UTF-8 的名字按 base64 算
        assert!(listed_names(&[vec![b'x'; 7_500]], limit).is_ok());
        assert!(listed_names(&[vec![0xff; 7_500]], limit).is_err());
        // 外壳也算：一万个空名字的原始字节是 0
        assert!(listed_names(&vec![Vec::new(); 10_000], limit).is_err());
        assert!(listed_names(&[], limit).unwrap().is_empty());
    }

    #[test]
    fn name_list_errors_carry_the_payload_limit_in_mib() {
        // 原始字节 3 MiB，远低于上限；转义后 18 MiB
        let names = vec![vec![1u8; 1024 * 1024]; 3];
        let payload = listed_names(&names, OBJECT_KEYS_PAYLOAD_LIMIT)
            .unwrap_err()
            .payload();
        assert_eq!(payload.code, "redis.json_keys_too_large");
        assert_eq!(
            payload.args.get("limitMib"),
            Some(&crate::error::ErrorArg::Int(12))
        );
        // 20 万个 7 字节的名字（e2e 里「仍然列出」的那种）放得下
        let names: Vec<Vec<u8>> = (0..200_000)
            .map(|i| format!("f{i:06}").into_bytes())
            .collect();
        assert!(listed_names(&names, OBJECT_KEYS_PAYLOAD_LIMIT).is_ok());
    }

    #[test]
    fn windows_are_capped() {
        let names = vec!["YQ==".to_string(); WINDOW_LIMIT];
        assert_eq!(decode_names(&names).unwrap().len(), WINDOW_LIMIT);
        let names = vec!["YQ==".to_string(); WINDOW_LIMIT + 1];
        assert_eq!(code(decode_names(&names)), "redis.invalid_command");
        assert_eq!(
            code(decode_names(&["!".to_string()])),
            "redis.invalid_command"
        );
    }

    /* 回复形状 */

    #[test]
    fn path_cells_cover_every_observed_shape() {
        let found = bulk("object");
        assert_eq!(path_cell(Some(&one(found.clone()))), Cell::One(&found));
        assert_eq!(path_cell(Some(&Value::Array(vec![]))), Cell::NoMatch);
        assert_eq!(path_cell(Some(&Value::Nil)), Cell::Nil);
        assert_eq!(path_cell(Some(&error("ERR syntax error"))), Cell::Rejected);
        assert_eq!(path_cell(None), Cell::Rejected);
        assert_eq!(
            path_cell(Some(&Value::Array(vec![Value::Int(1), Value::Int(2)]))),
            Cell::Many
        );
        // 切片：按位置取，越过末尾是「没有了」
        let slice = Value::Array(vec![bulk("integer"), bulk("string")]);
        assert_eq!(slice_cell(Some(&slice), 1), Cell::One(&bulk("string")));
        assert_eq!(slice_cell(Some(&slice), 2), Cell::Gone);
        assert_eq!(slice_cell(Some(&Value::Nil), 0), Cell::Nil);
        assert_eq!(
            slice_cell(Some(&error("ERR syntax error")), 0),
            Cell::Rejected
        );
    }

    fn probe(cells: [Value; 4]) -> Probe {
        classify(
            path_cell(Some(&cells[0])),
            path_cell(Some(&cells[1])),
            path_cell(Some(&cells[2])),
            path_cell(Some(&cells[3])),
        )
        .unwrap()
    }

    fn nil1() -> Value {
        one(Value::Nil)
    }

    #[test]
    fn containers_and_long_strings_settle_in_the_first_batch() {
        assert_eq!(
            probe([one(bulk("object")), one(Value::Int(3)), nil1(), nil1()]),
            settled(JsonValue::Object { len: 3 })
        );
        // valkey-json 的类型词是 simple string
        assert_eq!(
            probe([
                one(Value::SimpleString("array".into())),
                nil1(),
                one(Value::Int(0)),
                nil1()
            ]),
            settled(JsonValue::Array { len: 0 })
        );
        let long = MEMBER_VALUE_LIMIT as i64 + 1;
        assert_eq!(
            probe([one(bulk("string")), nil1(), nil1(), one(Value::Int(long))]),
            settled(JsonValue::String {
                bytes: long as u64,
                value: None
            })
        );
        assert_eq!(
            probe([one(bulk("string")), nil1(), nil1(), one(Value::Int(5))]),
            Probe::Fetch
        );
        for scalar in ["integer", "number", "boolean", "null"] {
            assert_eq!(
                probe([one(bulk(scalar)), nil1(), nil1(), nil1()]),
                Probe::Fetch
            );
        }
    }

    #[test]
    fn first_batch_verdicts() {
        // 不在了
        assert_eq!(
            probe([
                Value::Array(vec![]),
                Value::Array(vec![]),
                Value::Array(vec![]),
                Value::Array(vec![])
            ]),
            Probe::Settled(JsonEntry::Missing)
        );
        // Dragonfly 拒绝路径：每一格都是错误 —— 和 key 中途被换成别的类型分不出来，待定
        let rejected = error("ERR syntax error");
        assert_eq!(
            probe([
                rejected.clone(),
                rejected.clone(),
                rejected.clone(),
                rejected
            ]),
            Probe::Doubtful
        );
        // 匹配了多处：服务端没把名字当成一个名字，与 key 无关
        assert_eq!(
            probe([
                Value::Array(vec![bulk("integer"), bulk("string")]),
                nil1(),
                nil1(),
                nil1()
            ]),
            Probe::Settled(JsonEntry::Unaddressable)
        );
        // valkey-json 拒绝路径：JSON.TYPE 回 nil、其余报错 —— 和 key 中途被删分不出来，待定
        let syntax = error("SYNTAXERR Invalid JSON path");
        assert_eq!(
            probe([Value::Nil, syntax.clone(), syntax.clone(), syntax]),
            Probe::Doubtful
        );
        // TYPE 说有、长度命令没有匹配：这条命令认不了这条路径，或两条命令之间没了
        assert_eq!(
            probe([
                one(bulk("object")),
                Value::Array(vec![]),
                Value::Array(vec![]),
                Value::Array(vec![])
            ]),
            Probe::Doubtful
        );
        // 两条命令之间换了种类：TYPE 说 object，OBJLEN 已是 [nil]
        assert_eq!(
            probe([one(bulk("object")), nil1(), one(Value::Int(2)), nil1()]),
            Probe::Settled(JsonEntry::Stale)
        );
        assert_eq!(
            probe([one(bulk("string")), nil1(), nil1(), nil1()]),
            Probe::Settled(JsonEntry::Stale)
        );
        // RESP3 RedisJSON 对不存在的 key：[nil]
        assert_eq!(probe([nil1(), nil1(), nil1(), nil1()]), Probe::Doubtful);
        // 不认识的类型词不是路径问题
        assert!(classify(
            path_cell(Some(&one(bulk("decimal")))),
            Cell::NoMatch,
            Cell::NoMatch,
            Cell::NoMatch
        )
        .is_err());
    }

    #[test]
    fn dragonfly_big_integers_are_numbers_not_stale() {
        // TYPE 报 string，STRLEN 是数字的位数，GET 回来是数字字面量
        assert_eq!(
            probe([one(bulk("string")), nil1(), nil1(), one(Value::Int(30))]),
            Probe::Fetch
        );
        assert_eq!(
            read_fetched(Some(&bulk("[123456789012345678901234567890]"))).unwrap(),
            JsonEntry::Ok {
                value: JsonValue::Number {
                    literal: "123456789012345678901234567890".into()
                }
            }
        );
    }

    #[test]
    fn slices_that_shrink_between_commands_are_stale() {
        let types = Value::Array(vec![bulk("integer"), bulk("object"), bulk("string")]);
        let objlen = Value::Array(vec![Value::Nil, Value::Int(4)]);
        let arrlen = Value::Array(vec![Value::Nil, Value::Nil]);
        let strlen = Value::Array(vec![Value::Nil, Value::Nil]);
        let at = |offset| {
            classify(
                slice_cell(Some(&types), offset),
                slice_cell(Some(&objlen), offset),
                slice_cell(Some(&arrlen), offset),
                slice_cell(Some(&strlen), offset),
            )
            .unwrap()
        };
        assert_eq!(at(0), Probe::Fetch);
        assert_eq!(at(1), settled(JsonValue::Object { len: 4 }));
        // TYPE 切片里还有第 2 项，STRLEN 切片里已经没有了
        assert_eq!(at(2), Probe::Settled(JsonEntry::Stale));
    }

    #[test]
    fn second_batch_verdicts() {
        let ok = |value| JsonEntry::Ok { value };
        assert_eq!(
            read_fetched(Some(&bulk("[-0.0]"))).unwrap(),
            ok(JsonValue::Number {
                literal: "-0.0".into()
            })
        );
        assert_eq!(
            read_fetched(Some(&bulk("[true]"))).unwrap(),
            ok(JsonValue::Boolean { value: true })
        );
        assert_eq!(
            read_fetched(Some(&bulk("[null]"))).unwrap(),
            ok(JsonValue::Null)
        );
        assert_eq!(
            read_fetched(Some(&bulk(r#"["中"]"#))).unwrap(),
            ok(string_value("中".as_bytes()))
        );
        // 第一批说是标量，第二批回来是容器：两批之间被改了
        assert_eq!(
            read_fetched(Some(&bulk(r#"[{"a":1}]"#))).unwrap(),
            JsonEntry::Stale
        );
        // 两批之间被删了
        assert_eq!(read_fetched(Some(&bulk("[]"))).unwrap(), JsonEntry::Missing);
        assert_eq!(
            read_fetched(Some(&error("ERR syntax error"))).unwrap(),
            JsonEntry::Unaddressable
        );
        assert_eq!(
            read_fetched(Some(&bulk("[1,2]"))).unwrap(),
            JsonEntry::Unaddressable
        );
        assert!(read_fetched(Some(&bulk("garbage"))).is_err());
    }

    #[test]
    fn targets_must_still_be_the_requested_kind() {
        let object = one(bulk("object"));
        let len = one(Value::Int(2));
        assert_eq!(
            check_target(
                path_cell(Some(&object)),
                Some(path_cell(Some(&len))),
                JsonKind::Object
            )
            .unwrap(),
            Target::Found(Some(2))
        );
        assert_eq!(
            check_target(path_cell(Some(&object)), None, JsonKind::Object).unwrap(),
            Target::Found(None)
        );
        assert_eq!(
            code(check_target(
                path_cell(Some(&object)),
                None,
                JsonKind::Array
            )),
            "redis.json_node_changed"
        );
        assert_eq!(
            code(check_target(
                path_cell(Some(&Value::Array(vec![]))),
                None,
                JsonKind::Array
            )),
            "redis.json_path_missing"
        );
        // 被拒：可能是路径用不了，也可能是 key 中途被换成了别的类型，要复核 TYPE key
        for rejected in [
            error("ERR syntax error"),
            error("WRONGTYPE Operation against a key holding the wrong kind of value"),
        ] {
            assert_eq!(
                check_target(path_cell(Some(&rejected)), None, JsonKind::Object).unwrap(),
                Target::Doubtful
            );
        }
        assert_eq!(
            code(check_target(
                path_cell(Some(&Value::Array(vec![bulk("object"), bulk("array")]))),
                None,
                JsonKind::Object
            )),
            "redis.json_path_unaddressable"
        );
        // 长度命令执行时已经换了种类
        assert_eq!(
            code(check_target(
                path_cell(Some(&object)),
                Some(path_cell(Some(&nil1()))),
                JsonKind::Object
            )),
            "redis.json_node_changed"
        );
        assert_eq!(
            check_target(path_cell(Some(&Value::Nil)), None, JsonKind::Object).unwrap(),
            Target::Doubtful
        );
        assert_eq!(
            check_target(
                path_cell(Some(&object)),
                Some(path_cell(Some(&Value::Array(vec![])))),
                JsonKind::Object
            )
            .unwrap(),
            Target::Doubtful
        );
    }

    #[test]
    fn name_lists_are_read_from_objkeys() {
        let names = one(Value::Array(vec![bulk("a"), Value::BulkString(vec![0xff])]));
        assert_eq!(
            read_names(path_cell(Some(&names))).unwrap(),
            Some(vec![b"a".to_vec(), vec![0xff]])
        );
        assert_eq!(
            code(read_names(path_cell(Some(&nil1())))),
            "redis.json_node_changed"
        );
        assert_eq!(
            code(read_names(path_cell(Some(&Value::Array(vec![]))))),
            "redis.json_path_missing"
        );
        // 被拒、nil：交给调用方复核 TYPE key
        assert_eq!(
            read_names(path_cell(Some(&error("WRONGTYPE wrong kind")))).unwrap(),
            None
        );
        assert_eq!(read_names(path_cell(Some(&Value::Nil))).unwrap(), None);
    }

    /// key 在第一批中途被换成别的类型：父节点与每个名字的格子都是 WRONGTYPE。不能整窗定成「无法按路径访问」，
    /// 要让第二批带上 `TYPE key` 复核，由它报 `redis.json_key_changed`。
    #[test]
    fn rejected_cells_force_the_second_batch_to_recheck_the_key() {
        let wrongtype = error("WRONGTYPE Operation against a key holding the wrong kind of value");
        // 第一批：TYPE key（还是 ReJSON-RL）、父节点的 JSON.TYPE、两个名字各四格
        let mut reply = vec![Value::SimpleString("ReJSON-RL".into()), wrongtype.clone()];
        reply.extend(std::iter::repeat_n(wrongtype.clone(), 8));
        assert!(check_reply(&[("TYPE", true), ("JSON.TYPE", true)], &reply).is_ok());
        // 父节点待定（窗口请求据此补发 TYPE key），而不是直接报 unaddressable
        assert_eq!(
            check_target(path_cell(reply.get(1)), None, JsonKind::Object).unwrap(),
            Target::Doubtful
        );
        // 每个名字也都待定，第二批一定会发
        let probes = object_window_probes(
            &reply[2..],
            vec![Some(b"$['a']".to_vec()), Some(b"$['b']".to_vec()), None],
        )
        .unwrap();
        assert_eq!(probes[0].0, Probe::Doubtful);
        assert_eq!(probes[1].0, Probe::Doubtful);
        assert_eq!(probes[2].0, Probe::Settled(JsonEntry::Unaddressable));
        assert!(needs_second_batch(&probes));
        // 第二批的 TYPE key 说 key 不是 JSON 了：整个请求是 json_key_changed
        assert_eq!(
            check_reply(&[("TYPE", true)], &[Value::SimpleString("string".into())])
                .unwrap_err()
                .payload()
                .code,
            "redis.json_key_changed"
        );
        // 第二批的 TYPE key 说还是 JSON：待定的才定成 unaddressable
        let (entries, recheck) =
            finish(probes, &[Value::SimpleString("ReJSON-RL".into())]).unwrap();
        assert_eq!(
            entries,
            vec![
                JsonEntry::Unaddressable,
                JsonEntry::Unaddressable,
                JsonEntry::Unaddressable
            ]
        );
        assert!(!recheck);
    }

    #[test]
    fn a_rejected_get_in_the_second_batch_rechecks_the_key() {
        let probes = vec![
            (Probe::Fetch, b"$['a']".to_vec()),
            (Probe::Fetch, b"$['b']".to_vec()),
            (settled(JsonValue::Array { len: 2 }), b"$['c']".to_vec()),
        ];
        assert!(needs_second_batch(&probes));
        // TYPE key 之后、第二条 GET 之前 key 被换掉了
        let reply = [
            Value::SimpleString("ReJSON-RL".into()),
            bulk("[1]"),
            error("WRONGTYPE Operation against a key holding the wrong kind of value"),
        ];
        let (entries, recheck) = finish(probes, &reply).unwrap();
        assert_eq!(
            entries[0],
            JsonEntry::Ok {
                value: JsonValue::Number {
                    literal: "1".into()
                }
            }
        );
        assert_eq!(entries[1], JsonEntry::Unaddressable);
        assert_eq!(
            entries[2],
            JsonEntry::Ok {
                value: JsonValue::Array { len: 2 }
            }
        );
        assert!(recheck);
        // 都取到了：不用复核
        let probes = vec![(Probe::Fetch, b"$['a']".to_vec())];
        let reply = [Value::SimpleString("ReJSON-RL".into()), bulk("[true]")];
        assert!(!finish(probes, &reply).unwrap().1);
        // 全都已有定论：不发第二批
        let settled_only = vec![(Probe::Settled(JsonEntry::Missing), Vec::new())];
        assert!(!needs_second_batch(&settled_only));
    }

    #[test]
    fn full_values_must_still_be_strings() {
        assert_eq!(
            read_full_string(Some(&bulk(r#"["a\nb"]"#))).unwrap(),
            Some(b"a\nb".to_vec())
        );
        assert_eq!(
            code(read_full_string(Some(&bulk(
                "[123456789012345678901234567890]"
            )))),
            "redis.json_node_changed"
        );
        assert_eq!(
            code(read_full_string(Some(&bulk("[]")))),
            "redis.json_path_missing"
        );
        assert_eq!(
            read_full_string(Some(&error("SYNTAXERR Invalid JSON path"))).unwrap(),
            None
        );
    }

    #[test]
    fn every_batch_is_checked_for_permissions_and_the_key_type() {
        let json = Value::SimpleString("ReJSON-RL".into());
        assert!(check_reply(
            &[("TYPE", true), ("JSON.GET", true)],
            &[json.clone(), bulk("[1]")]
        )
        .is_ok());
        // 任何一格 NOPERM：整个请求是权限问题，不是「这条路径用不了」
        let denied = check_reply(
            &[("TYPE", true), ("JSON.OBJKEYS", true)],
            &[
                json.clone(),
                error("NOPERM probe-ro has no ACL permissions"),
            ],
        )
        .unwrap_err();
        assert!(matches!(
            &denied,
            AppError::PermissionDenied { command: Some(command), .. } if command == "JSON.OBJKEYS"
        ));
        // 可有可无的一格（内存估计）被挡：读成「没有」，不让请求失败
        assert!(check_reply(
            &[("TYPE", true), ("JSON.DEBUG", false)],
            &[json, error("NOPERM probe-ro has no ACL permissions")],
        )
        .is_ok());
        for gone in [
            Value::SimpleString("none".into()),
            Value::SimpleString("string".into()),
        ] {
            assert_eq!(
                check_reply(&[("TYPE", true)], &[gone])
                    .unwrap_err()
                    .payload()
                    .code,
                "redis.json_key_changed"
            );
        }
    }

    /* 文本 */

    #[test]
    fn text_targets_only_need_to_exist() {
        for kind in ["object", "integer", "string"] {
            assert_eq!(
                check_node(path_cell(Some(&one(bulk(kind))))).unwrap(),
                Target::Found(None)
            );
        }
        assert_eq!(
            code(check_node(path_cell(Some(&Value::Array(vec![]))))),
            "redis.json_path_missing"
        );
        // 被拒、nil：可能是 key 中途没了，复核
        for doubtful in [Value::Nil, error("ERR syntax error"), nil1()] {
            assert_eq!(
                check_node(path_cell(Some(&doubtful))).unwrap(),
                Target::Doubtful
            );
        }
    }

    #[test]
    fn text_is_the_single_match_verbatim_and_never_truncated() {
        let text = r#"{"big":123456789012345678901234567890,"z":-0.0,"s":"a\"]"}"#;
        assert_eq!(
            read_text(Some(&bulk(&format!("[{text}]")))).unwrap(),
            Some(text.as_bytes().to_vec())
        );
        // 非 UTF-8 的字符串原样保留，交给 text_from_bytes 出 base64
        let reply = Value::BulkString(b"[\"a\xffb\"]".to_vec());
        assert_eq!(
            read_text(Some(&reply)).unwrap(),
            Some(b"\"a\xffb\"".to_vec())
        );
        assert_eq!(
            code(read_text(Some(&bulk("[]")))),
            "redis.json_path_missing"
        );
        assert_eq!(
            code(read_text(Some(&bulk("[1,2]")))),
            "redis.json_path_unaddressable"
        );
        assert_eq!(read_text(Some(&error("ERR syntax error"))).unwrap(), None);
        assert_eq!(read_text(Some(&Value::Nil)).unwrap(), None);
        // 正好到上限可以；多一个字节整份拒绝
        let at_limit = format!("[\"{}\"]", "x".repeat(FULL_VALUE_LIMIT - 2));
        assert_eq!(
            read_text(Some(&bulk(&at_limit)))
                .unwrap()
                .map(|text| text.len()),
            Some(FULL_VALUE_LIMIT)
        );
        let over = format!("[\"{}\"]", "x".repeat(FULL_VALUE_LIMIT - 1));
        let payload = read_text(Some(&bulk(&over))).unwrap_err().payload();
        assert_eq!(payload.code, "redis.json_text_too_large");
        assert_eq!(
            payload.args.get("limitMib"),
            Some(&crate::error::ErrorArg::Int(8))
        );
    }

    /* 写 */

    #[test]
    fn write_replies_that_mean_not_written() {
        let outcome = |cell: Value, written| write_outcome(Some(&cell), "JSON.SET", written);
        // JSON.SET：OK 是写进去了；NX / XX 不满足是 nil
        assert_eq!(outcome(Value::Okay, Written::Ok).unwrap(), None);
        assert_eq!(
            outcome(Value::SimpleString("OK".into()), Written::Ok).unwrap(),
            None
        );
        assert_eq!(
            outcome(Value::Nil, Written::Ok).unwrap(),
            Some("(nil)".to_string())
        );
        // ARRINSERT / ARRAPPEND：[新长度]；不是数组 [nil]，路径不在 []
        assert_eq!(
            outcome(one(Value::Int(3)), Written::ArrayLength).unwrap(),
            None
        );
        assert_eq!(
            outcome(nil1(), Written::ArrayLength).unwrap(),
            Some("[(nil)]".to_string())
        );
        assert_eq!(
            outcome(Value::Array(vec![]), Written::ArrayLength).unwrap(),
            Some("[]".to_string())
        );
        // DEL：删除数；没有可删的是 0（Dragonfly 对 STRING 也回 0）
        assert_eq!(outcome(Value::Int(1), Written::Count).unwrap(), None);
        assert_eq!(
            outcome(Value::Int(0), Written::Count).unwrap(),
            Some("0".to_string())
        );
        // 各家的错误：原文带回去，判因靠回读
        let detail = outcome(
            error("OUTOFBOUNDARIES Array index is out of bounds"),
            Written::ArrayLength,
        )
        .unwrap()
        .unwrap();
        assert!(detail.contains("Array index is out of bounds"), "{detail}");
        // 权限：直接报，不回读
        let denied = write_outcome(
            Some(&error(
                "NOPERM User reader has no permissions to run the 'json.del' command",
            )),
            "JSON.DEL",
            Written::Count,
        )
        .unwrap_err();
        assert!(matches!(denied, AppError::PermissionDenied { .. }));
        assert_eq!(
            write_outcome(None, "JSON.DEL", Written::Count).unwrap(),
            Some("(no reply)".to_string())
        );
    }

    #[test]
    fn write_failures_are_explained_by_reading_back() {
        let object = one(bulk("object"));
        let array = one(bulk("array"));
        let integer = one(bulk("integer"));
        let missing = Value::Array(vec![]);
        let rejected = error("ERR syntax error");
        let judge = |cells: &[(&Value, Expect)]| {
            let cells: Vec<(Cell<'_>, Expect)> = cells
                .iter()
                .map(|(cell, expect)| (path_cell(Some(cell)), *expect))
                .collect();
            write_failure(&cells, "(nil)".into()).payload()
        };
        let object_parent = Expect::Kind(JsonKind::Object);
        // 修改、删除：父节点或目标不在
        assert_eq!(
            judge(&[(&object, Expect::Exists), (&missing, Expect::Exists)]).code,
            "redis.json_path_missing"
        );
        // 新增字段：父节点不在、换成了数组、名字已被占用
        assert_eq!(
            judge(&[(&missing, object_parent), (&missing, Expect::Absent)]).code,
            "redis.json_path_missing"
        );
        assert_eq!(
            judge(&[(&array, object_parent), (&missing, Expect::Absent)]).code,
            "redis.json_node_changed"
        );
        assert_eq!(
            judge(&[(&object, object_parent), (&integer, Expect::Absent)]).code,
            "redis.json_path_exists"
        );
        // 插入：目标已不是数组
        assert_eq!(
            judge(&[(&object, Expect::Kind(JsonKind::Array))]).code,
            "redis.json_node_changed"
        );
        // 路径被拒（Dragonfly 的错误、valkey-json 的 nil）先于别的结论
        for refused in [&rejected, &Value::Nil] {
            assert_eq!(
                judge(&[(&object, object_parent), (refused, Expect::Absent)]).code,
                "redis.json_path_unaddressable"
            );
        }
        // 都对得上：判不出原因，带上服务端的原话（插入的下标越过了末尾……）
        let payload = judge(&[(&array, Expect::Kind(JsonKind::Array))]);
        assert_eq!(payload.code, "redis.json_not_written");
        assert_eq!(payload.detail.as_deref(), Some("(nil)"));
        let payload = judge(&[(&object, object_parent), (&missing, Expect::Absent)]);
        assert_eq!(payload.code, "redis.json_not_written");
    }

    #[test]
    fn names_with_json_pointer_characters_are_not_created_by_path() {
        for name in ["/", "x/y", "~", "~0", "~1", "a~b", "q'/x"] {
            assert!(!creatable(name.as_bytes()), "{name:?}");
        }
        for name in ["plain", "a.b", "@type", "中文", "", "it's", "x\\y"] {
            assert!(creatable(name.as_bytes()), "{name:?}");
        }
    }

    /* 查询 */

    #[test]
    fn query_results_are_the_server_text_truncated_for_ipc() {
        // 多处匹配、旧式路径：原文照给，不解析
        for reply in [r#"[1,2,"three"]"#, r#"{"x":1}"#, "[]", "1.0"] {
            let text = query_result(Some(&bulk(reply))).unwrap();
            assert_eq!(text.text.as_deref(), Some(reply));
            assert_eq!(text.total_bytes, None);
        }
        // 非 UTF-8（valkey-json）：base64
        let text = query_result(Some(&Value::BulkString(b"[\"a\xffb\"]".to_vec()))).unwrap();
        assert_eq!(text.text, None);
        assert!(text.base64.is_some());
        // 超过上限：截断，带回总字节数
        let big = format!("[\"{}\"]", "x".repeat(FULL_VALUE_LIMIT));
        let text = query_result(Some(&bulk(&big))).unwrap();
        assert_eq!(text.total_bytes, Some(big.len() as u64));
        assert_eq!(text.text.map(|text| text.len()), Some(FULL_VALUE_LIMIT));
    }

    #[test]
    fn query_errors_carry_the_server_text() {
        let payload = query_result(Some(&error("ERR syntax error")))
            .unwrap_err()
            .payload();
        assert_eq!(payload.code, "redis.command_failed");
        assert!(payload.detail.unwrap().contains("syntax error"));
        assert!(matches!(
            query_result(Some(&error(
                "NOPERM User reader has no permissions to run the 'json.get' command"
            ))),
            Err(AppError::PermissionDenied { .. })
        ));
        assert_eq!(
            code(query_result(Some(&Value::Nil))),
            "redis.json_key_changed"
        );
        // 空串各家意思不同，不发；只有空白的照样发（那是用户写的）
        assert_eq!(code(check_query("")), "redis.invalid_command");
        assert!(check_query(" ").is_ok());
        assert!(check_query(".").is_ok());
    }

    #[test]
    fn array_indexes_must_be_integers_that_fit_i64() {
        let number = |text: &str| serde_json::from_str::<serde_json::Number>(text).unwrap();
        assert_eq!(array_index(&number("0")).unwrap(), 0);
        assert_eq!(array_index(&number("-1")).unwrap(), -1);
        assert_eq!(
            array_index(&number("9223372036854775807")).unwrap(),
            i64::MAX
        );
        for bad in ["9223372036854775808", "1.5", "1e3"] {
            assert_eq!(code(array_index(&number(bad))), "redis.invalid_command");
        }
    }

    #[test]
    fn root_write_script_results() {
        assert!(root_write_outcome(Ok(Value::Int(1))).is_ok());
        // TYPE 不是 ReJSON-RL（STRING、key 不在了）：什么都没写
        assert_eq!(
            code(root_write_outcome(Ok(Value::Int(0)))),
            "redis.json_key_changed"
        );
        // 脚本里的 JSON.SET 拒绝了这个值
        let payload = root_write_outcome(Err(AppError::RedisCommandFailed(
            "LIMIT Document path nesting limit is exceeded script: on @user_script:6.".into(),
        )))
        .unwrap_err()
        .payload();
        assert_eq!(payload.code, "redis.json_not_written");
        assert!(payload.detail.unwrap().contains("nesting limit"));
        // 能力与权限错误原样
        let unsupported = root_write_outcome(Err(AppError::CapabilityUnsupported {
            capability: CapabilityId::Scripting,
            reason: None,
            detail: Some("unknown command 'EVAL'".into()),
        }));
        assert_eq!(code(unsupported), "redis.capability_unsupported");
    }

    #[test]
    fn the_root_script_checks_the_type_before_touching_anything() {
        let check = ROOT_WRITE_SCRIPT.find("'ReJSON-RL'").unwrap();
        let ttl = ROOT_WRITE_SCRIPT.find("PTTL").unwrap();
        let set = ROOT_WRITE_SCRIPT.find("JSON.SET").unwrap();
        let expire = ROOT_WRITE_SCRIPT.find("PEXPIRE").unwrap();
        assert!(check < ttl && ttl < set && set < expire);
        assert!(ROOT_WRITE_SCRIPT.contains("KEYS[1], '$', ARGV[1]"));
    }

    /* IPC 形状 */

    #[test]
    fn shapes_match_ipc_ts() {
        use serde_json::json;
        assert_eq!(
            serde_json::to_value(JsonEntry::Ok {
                value: JsonValue::String {
                    bytes: 1,
                    value: None
                }
            })
            .unwrap(),
            json!({ "state": "ok", "value": { "kind": "string", "bytes": 1, "value": null } })
        );
        assert_eq!(
            serde_json::to_value(JsonEntry::Unaddressable).unwrap(),
            json!({ "state": "unaddressable" })
        );
        assert_eq!(
            serde_json::to_value(JsonValue::Null).unwrap(),
            json!({ "kind": "null" })
        );
        assert_eq!(
            serde_json::to_value(JsonValue::Number {
                literal: "1.0".into()
            })
            .unwrap(),
            json!({ "kind": "number", "literal": "1.0" })
        );
        assert_eq!(
            serde_json::to_value(JsonObjectKeys::TooWide {
                len: 60_000,
                can_force: true
            })
            .unwrap(),
            json!({ "status": "tooWide", "len": 60_000, "canForce": true })
        );
        assert_eq!(
            serde_json::to_value(JsonObjectKeys::Listed {
                len: 1,
                names: vec![text_from_bytes(b"a")]
            })
            .unwrap(),
            json!({ "status": "listed", "len": 1, "names": [{ "text": "a", "base64": null, "totalBytes": null }] })
        );
        assert_eq!(
            serde_json::to_value(JsonArrayWindow {
                len: 3,
                entries: vec![JsonEntry::Missing, JsonEntry::Stale]
            })
            .unwrap(),
            json!({ "len": 3, "entries": [{ "state": "missing" }, { "state": "stale" }] })
        );
    }
}
