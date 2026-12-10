//! `TYPE` 回复 → 前端认的类型 id。
//!
//! 内建类型的回复本身就是 id（`string`、`hash`……）。模块类型的回复是模块自己起的名字
//! （RedisJSON、valkey-json、Dragonfly 的 JSON 都回 `ReJSON-RL`），前端不该认识这种串，
//! 所以在后端一处换成稳定 id。产出 keyType 的地方都经过这里：`connection::annotate_keys`
//! （侧栏扫描与扫描任务的事件项）、`connection::get_key_meta`、克隆快照（`clone_task`）。
//! 见 doc/backend/ipc-contract.md「类型识别」。

use crate::services::redis_values;

/// JSON 文档的类型 id。
pub(crate) const JSON: &str = "json";

/// 模块类型的 `TYPE` 回复 → 稳定 id。
///
/// 与前端 `src/lib/keyTypes.ts` 的 `KEY_TYPES` 一起加：登记一个前端不认识的 id，与透传原文没有区别。
/// 没登记的模块类型原样透传，前端照旧显示「未知」；界面用不到的类型不预先登记，没人用的条目没人验证。
const MODULE_TYPES: &[(&str, &str)] = &[("ReJSON-RL", JSON)];

/// 服务端内建的类型。`OBJECT ENCODING` 只对它们有意义：模块类型一律回 `raw`。
const BUILTIN_TYPES: &[&str] = &["string", "hash", "list", "set", "zset", "stream"];

/// `TYPE` 的回复 → 类型 id。登记过的模块类型换成稳定 id，其余原样返回。
pub(crate) fn normalize_key_type(reply: String) -> String {
    MODULE_TYPES
        .iter()
        .find(|(raw, _)| *raw == reply)
        .map(|(_, id)| (*id).to_string())
        .unwrap_or(reply)
}

/// pipeline 里 `TYPE` 那一格 → 类型 id。
///
/// `none`（key 在两条命令之间消失）、被 ACL 挡掉、形状不对都是 `None`，
/// 同 `redis_values::optional_value` 的口径。
pub(crate) fn key_type_cell(cell: Option<&redis::Value>) -> Option<String> {
    redis_values::optional_value::<String>(cell)
        .filter(|reply| reply != "none")
        .map(normalize_key_type)
}

/// 是不是服务端内建的类型。不是的（模块类型，登记与否）不发 `OBJECT ENCODING`。
pub(crate) fn is_builtin_type(key_type: &str) -> bool {
    BUILTIN_TYPES.contains(&key_type)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registered_module_types_become_stable_ids() {
        assert_eq!(normalize_key_type("ReJSON-RL".into()), "json");
    }

    #[test]
    fn builtin_and_unregistered_types_pass_through() {
        for reply in ["string", "hash", "list", "set", "zset", "stream"] {
            assert_eq!(normalize_key_type(reply.into()), reply);
        }
        // 没有查看器的模块类型：原样透传，前端显示「未知」
        for reply in ["TSDB-TYPE", "MBbloom--", "vectorset", "rejson-rl"] {
            assert_eq!(normalize_key_type(reply.into()), reply);
        }
    }

    #[test]
    fn type_cells_map_and_drop_missing_keys() {
        // RESP2 的 TYPE 是 simple string；也接住 bulk string
        assert_eq!(
            key_type_cell(Some(&redis::Value::SimpleString("ReJSON-RL".into()))).as_deref(),
            Some("json")
        );
        assert_eq!(
            key_type_cell(Some(&redis::Value::BulkString(b"hash".to_vec()))).as_deref(),
            Some("hash")
        );
        assert_eq!(
            key_type_cell(Some(&redis::Value::SimpleString("none".into()))),
            None
        );
        assert_eq!(key_type_cell(None), None);
        assert_eq!(key_type_cell(Some(&redis::Value::Nil)), None);
    }

    #[test]
    fn only_builtin_types_have_an_object_encoding() {
        assert!(is_builtin_type("string"));
        assert!(is_builtin_type("stream"));
        assert!(!is_builtin_type(JSON));
        assert!(!is_builtin_type("ReJSON-RL"));
        assert!(!is_builtin_type("TSDB-TYPE"));
    }
}
