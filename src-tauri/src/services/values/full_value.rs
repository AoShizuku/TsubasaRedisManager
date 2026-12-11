use super::stream_write::{invalid_stream_id, parse_stream_id, stream_fault};
use super::string::windowed_string_value;
use super::{as_map_entries, decode_arg, FULL_VALUE_LIMIT};
use crate::error::{AppError, AppResult, ErrorCode};
use crate::models::RedisText;
use crate::services::connection::session_runtime;
use crate::services::redis_values::{decode_key, optional_bytes, text_from_bytes_limited};
use crate::state::AppState;
use serde::Deserialize;

/* ── 按定位符重取完整值 ───────────────────────────────── */

/// 一个值在库里的定位符。
///
/// **这不是 `redis_get_key_detail` 的覆辙。** 那个撑不住是因为它把三种不同的
/// **分页语义**（游标 / 下标 / ID 区间）塞进一个签名：参数互斥、返回形状随类型变。
/// 这里是**同一个语义**（按定位符取单个完整值）的几种定位形态，返回形状恒定是
/// `RedisText`，是真正的 sum type。
///
/// **没有 Set / ZSet 变体，而且补不出来**：集合成员本身既是值又是定位符，
/// 要精确定位它得先有完整成员，而你正是因为它被截断了才要重取。这是 Redis 的
/// 数据模型而不是实现偷懒，界面上要如实说出这个原因。
/// 两条都见 `doc/backend/ipc-contract.md`「完整值重取」。
#[derive(Debug, Clone, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ValueRef {
    String {
        key_base64: String,
    },
    HashField {
        key_base64: String,
        /// field 可以是任意字节，所以跟写入参数一样走 base64。
        field_base64: String,
    },
    ListIndex {
        key_base64: String,
        index: i64,
    },
    /// 按 entry 内的**下标**定位：字段允许重名，按名字会取到第一个同名字段。
    /// `field_base64` 只用来校验该位置的字段名 —— key 被删掉再用显式 ID 重建后，
    /// 同一个 `id + index` 会指向另一条内容。
    StreamField {
        key_base64: String,
        id: String,
        index: usize,
        field_base64: String,
    },
    /// JSON 字符串节点：key + 路径段。目标已不是字符串报 `redis.json_node_changed`，不回空值。
    /// 读法在 `json::get_full_string`，见 doc/backend/json.md「大字符串」。
    Json {
        key_base64: String,
        path: Vec<super::json::JsonSegment>,
    },
}

/// 成员定位符 → 一条只读命令。
///
/// 单独抽出来是为了能单测：命令名或参数顺序错了，`get_full_value` 只会
/// 安静地回一个空值，而单元测试能看见。
fn full_value_command(target: &ValueRef) -> AppResult<redis::Cmd> {
    match target {
        // string 不在这里：整值 GET 对大 key 是服务端内存放大 + 必超时，
        // `get_full_value` 把它分流进 `windowed_string_value` 的窗口路径。
        // 这一臂只防直接调用 —— 谁想加回 GET，先看 `string_window_probe`。
        ValueRef::String { .. } => Err(AppError::InvalidCommand(
            "string locators take the windowed pipeline path".into(),
        )),
        // 两批读取（先确认还是字符串再 GET），在 `json::get_full_string`
        ValueRef::Json { .. } => Err(AppError::InvalidCommand(
            "json locators take the json read path".into(),
        )),
        ValueRef::HashField {
            key_base64,
            field_base64,
        } => {
            let key = decode_key(key_base64)?;
            // 必须按原始字节发：拿界面上显示的那串十六进制去 HGET，取回来的永远是 nil
            let field = decode_arg(field_base64)?;
            let mut command = redis::cmd("HGET");
            command.arg(key).arg(field);
            Ok(command)
        }
        ValueRef::ListIndex { key_base64, index } => {
            let key = decode_key(key_base64)?;
            let mut command = redis::cmd("LINDEX");
            command.arg(key).arg(*index);
            Ok(command)
        }
        ValueRef::StreamField {
            key_base64,
            id,
            field_base64,
            ..
        } => {
            let key = decode_key(key_base64)?;
            // `-` / `+` 之类的区间端点会取到别的条目，只收完整 ID
            if parse_stream_id(id).is_none() {
                return Err(invalid_stream_id("entry", id));
            }
            // 字段名在取回后才比较（`stream_field_value`），这里只让坏的 base64 先失败
            decode_arg(field_base64)?;
            // XRANGE 是 entry 粒度的：整条搬回来再取一格，上限只保护 IPC
            let mut command = redis::cmd("XRANGE");
            command.arg(key).arg(id).arg(id).arg("COUNT").arg(1);
            Ok(command)
        }
    }
}

/// `XRANGE id id COUNT 1` 的回复 → 第 `index` 对字段的值。
///
/// 三种对不上都报错，**绝不回空值**：空值在抽屉里看起来就是「这个字段是空串」，
/// 而 `hashField` 取到 nil 回空值那条路在这里不成立。
fn stream_field_value(
    reply: redis::Value,
    index: usize,
    expected_field: &[u8],
) -> AppResult<RedisText> {
    let rows = match reply {
        redis::Value::Array(rows) => rows,
        _ => Vec::new(),
    };
    let Some(redis::Value::Array(mut parts)) = rows.into_iter().next() else {
        return Err(stream_fault(ErrorCode::StreamEntryMissing));
    };
    let fields = if parts.len() >= 2 {
        as_map_entries(parts.swap_remove(1))
    } else {
        Vec::new()
    };
    let pair = index
        .checked_mul(2)
        .and_then(|at| Some((fields.get(at)?, fields.get(at + 1)?)));
    let Some((name, value)) = pair else {
        return Err(stream_fault(ErrorCode::StreamFieldMissing));
    };
    if optional_bytes(Some(name)).as_deref() != Some(expected_field) {
        return Err(stream_fault(ErrorCode::StreamFieldMismatch));
    }
    let bytes = optional_bytes(Some(value)).unwrap_or_default();
    Ok(text_from_bytes_limited(&bytes, FULL_VALUE_LIMIT))
}

/// 按定位符取回单个值，上限 `FULL_VALUE_LIMIT`。
///
/// `total_bytes` 的契约不动：重取成功 → `None` → 允许保存；仍然超限 → 非空 →
/// 仍然只读。与 `doc/backend/ipc-contract.md`「截断契约」自洽。
pub async fn get_full_value(
    state: &AppState,
    connection_id: &str,
    target: &ValueRef,
) -> AppResult<RedisText> {
    // string 走与 get_string_value 同一条窗口路径，只是上限放大到
    // FULL_VALUE_LIMIT；成员值没有范围读命令，仍是取回后截断
    if let ValueRef::String { key_base64 } = target {
        let key = decode_key(key_base64)?;
        let runtime = session_runtime(state, connection_id).await?;
        let mut executor = runtime.executor.lock().await;
        return windowed_string_value(&mut executor, &key, FULL_VALUE_LIMIT).await;
    }
    if let ValueRef::Json { key_base64, path } = target {
        return super::json::get_full_string(state, connection_id, key_base64, path).await;
    }
    // 命令先拼好：base64 是坏的就该在借到连接之前失败
    let command = full_value_command(target)?;
    let runtime = session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;
    let value = executor.query_raw(command).await?;
    if let ValueRef::StreamField {
        index,
        field_base64,
        ..
    } = target
    {
        return stream_field_value(value, *index, &decode_arg(field_base64)?);
    }
    Ok(optional_bytes(Some(&value))
        .map(|bytes| text_from_bytes_limited(&bytes, FULL_VALUE_LIMIT))
        .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::values::test_support::{arg_bytes, bulk, packed};
    use base64::{engine::general_purpose, Engine as _};

    /* ── 按定位符重取完整值 ───────────────────────────── */

    fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
        haystack
            .windows(needle.len())
            .any(|window| window == needle)
    }

    #[test]
    fn each_member_locator_maps_to_its_own_read_command() {
        for (target, name) in [
            (
                ValueRef::HashField {
                    key_base64: general_purpose::STANDARD.encode("user:1"),
                    field_base64: "YQ==".into(),
                },
                "HGET",
            ),
            (
                ValueRef::ListIndex {
                    key_base64: general_purpose::STANDARD.encode("user:1"),
                    index: 3,
                },
                "LINDEX",
            ),
        ] {
            let command = full_value_command(&target).expect("command should build");
            assert!(
                packed(&command).contains(name),
                "{name} missing from {:?}",
                packed(&command)
            );
        }
    }

    /// string 定位符不许退回整值 GET —— 那是服务端内存放大 + 必超时，
    /// 它只能走 `windowed_string_value` 的窗口路径。
    #[test]
    fn a_string_locator_never_becomes_a_full_get() {
        let target = ValueRef::String {
            key_base64: general_purpose::STANDARD.encode("user:1"),
        };
        assert!(full_value_command(&target).is_err());
    }

    /// field 是任意字节。拿界面上显示的那串十六进制去 `HGET` 永远取不到东西 ——
    /// 跟抽屉必须收 `RedisText` 而不是 `textOf()` 后的字符串是同一个道理，
    /// 这里是它在后端一侧的对应物。
    #[test]
    fn hash_field_locator_sends_the_raw_bytes_not_their_hex_rendering() {
        let target = ValueRef::HashField {
            key_base64: general_purpose::STANDARD.encode("cache:user:1"),
            // 1f 8b 08 —— gzip 的魔数，界面上显示成 "1f 8b 08"
            field_base64: "H4sI".into(),
        };
        let command = full_value_command(&target).expect("command should build");
        let packed = command.get_packed_command();

        assert!(contains_bytes(&packed, &[0x1f, 0x8b, 0x08]));
        assert!(!contains_bytes(&packed, b"1f 8b 08"));
    }

    #[test]
    fn a_broken_field_locator_fails_before_any_connection_is_borrowed() {
        let target = ValueRef::HashField {
            key_base64: general_purpose::STANDARD.encode("user:1"),
            field_base64: "not base64!!".into(),
        };
        assert!(full_value_command(&target).is_err());
    }

    /// `src/types/ipc.ts` 里的 `ValueRef` 是手抄的镜像，没有生成器 ——
    /// 线上的字段名抄错了只有这里能发现。
    #[test]
    fn value_ref_deserializes_the_camel_case_wire_shape() {
        let target: ValueRef =
            serde_json::from_str(r#"{"kind":"hashField","keyBase64":"aw==","fieldBase64":"YQ=="}"#)
                .expect("hashField should deserialize");
        assert!(matches!(
            target,
            ValueRef::HashField { field_base64, .. } if field_base64 == "YQ=="
        ));

        let target: ValueRef =
            serde_json::from_str(r#"{"kind":"listIndex","keyBase64":"aw==","index":-1}"#)
                .expect("listIndex should deserialize");
        assert!(matches!(target, ValueRef::ListIndex { index: -1, .. }));

        let target: ValueRef = serde_json::from_str(r#"{"kind":"string","keyBase64":"aw=="}"#)
            .expect("string should parse");
        assert!(matches!(target, ValueRef::String { .. }));

        let target: ValueRef = serde_json::from_str(
            r#"{"kind":"streamField","keyBase64":"aw==","id":"5-1","index":2,"fieldBase64":"YQ=="}"#,
        )
        .expect("streamField should deserialize");
        assert!(matches!(
            target,
            ValueRef::StreamField { id, index: 2, field_base64, .. } if id == "5-1" && field_base64 == "YQ=="
        ));

        let target: ValueRef = serde_json::from_str(
            r#"{"kind":"json","keyBase64":"aw==","path":[{"name":"YQ=="},{"index":3}]}"#,
        )
        .expect("json should deserialize");
        assert!(matches!(
            &target,
            ValueRef::Json { key_base64, path } if key_base64 == "aw==" && path == &[
                crate::services::json::JsonSegment::Name { name: "YQ==".into() },
                crate::services::json::JsonSegment::Index { index: 3 },
            ]
        ));
        // JSON 的完整值不走单条命令
        assert!(full_value_command(&target).is_err());
    }

    /// 区间端点必须是同一个完整 ID：`XRANGE k - +` 会取到别的条目。
    #[test]
    fn stream_field_locator_reads_exactly_one_entry() {
        let target = ValueRef::StreamField {
            key_base64: general_purpose::STANDARD.encode("events"),
            id: "1700000000000-3".into(),
            index: 1,
            field_base64: "H4sI".into(),
        };
        let command = full_value_command(&target).expect("command should build");
        let args = arg_bytes(&command);
        let expected: Vec<&[u8]> = vec![
            b"XRANGE",
            b"events",
            b"1700000000000-3",
            b"1700000000000-3",
            b"COUNT",
            b"1",
        ];
        assert_eq!(args, expected);

        for id in ["-", "+", "1700000000000", "(5-1", "a-b"] {
            let target = ValueRef::StreamField {
                key_base64: general_purpose::STANDARD.encode("events"),
                id: id.into(),
                index: 0,
                field_base64: "YQ==".into(),
            };
            assert!(
                full_value_command(&target).is_err(),
                "{id} should be refused"
            );
        }
        let broken = ValueRef::StreamField {
            key_base64: general_purpose::STANDARD.encode("events"),
            id: "5-1".into(),
            index: 0,
            field_base64: "not base64!!".into(),
        };
        assert!(full_value_command(&broken).is_err());
    }

    fn xrange_reply(fields: &[&[u8]]) -> redis::Value {
        redis::Value::Array(vec![redis::Value::Array(vec![
            bulk(b"5-1"),
            redis::Value::Array(fields.iter().map(|field| bulk(field)).collect()),
        ])])
    }

    fn fault_code(result: AppResult<RedisText>) -> String {
        result.expect_err("should fail").payload().code
    }

    /// 字段重名时按下标取到的是**第二个**同名字段 —— 这就是定位符用下标不用字段名的原因。
    #[test]
    fn stream_field_takes_the_pair_at_its_index_even_with_duplicate_names() {
        let reply = xrange_reply(&[b"a", b"1", b"a", b"2"]);
        let text = stream_field_value(reply, 1, b"a").expect("second pair");
        assert_eq!(text.text.as_deref(), Some("2"));
        assert_eq!(text.total_bytes, None);
    }

    #[test]
    fn stream_field_never_turns_a_mismatch_into_an_empty_value() {
        assert_eq!(
            fault_code(stream_field_value(redis::Value::Array(Vec::new()), 0, b"a")),
            "redis.stream_entry_missing"
        );
        assert_eq!(
            fault_code(stream_field_value(xrange_reply(&[b"a", b"1"]), 0, b"b")),
            "redis.stream_field_mismatch"
        );
        // 这个位置上已经没有字段：与「名字不符」各有一句话
        assert_eq!(
            fault_code(stream_field_value(xrange_reply(&[b"a", b"1"]), 1, b"a")),
            "redis.stream_field_missing"
        );
        assert_eq!(
            fault_code(stream_field_value(
                xrange_reply(&[b"a", b"1"]),
                usize::MAX,
                b"a"
            )),
            "redis.stream_field_missing"
        );
    }

    /// 字段名按原始字节比较，不经过 UTF-8。
    #[test]
    fn stream_field_names_compare_as_raw_bytes() {
        let reply = xrange_reply(&[&[0x1f, 0x8b, 0x08], b"v"]);
        assert!(stream_field_value(reply.clone(), 0, &[0x1f, 0x8b, 0x08]).is_ok());
        assert!(stream_field_value(reply, 0, "\u{fffd}".as_bytes()).is_err());
    }

    /// Set / ZSet 没有变体，而且补不出来：成员既是值又是定位符。
    /// 谁想"补齐"这一格，先看 `doc/backend/ipc-contract.md`「完整值重取」。
    #[test]
    fn there_is_no_locator_for_a_collection_member() {
        assert!(
            serde_json::from_str::<ValueRef>(r#"{"kind":"setMember","keyBase64":"aw=="}"#).is_err()
        );
    }
}
