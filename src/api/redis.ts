import { call } from './invoke'
import { localizeCloneSnapshot, localizeTaskSnapshot } from './notices'
import { keyIdBase64, type KeyId } from '@/lib/redisKey'
import type {
  BitposResult,
  CloneTaskSnapshot,
  CreateKeyValue,
  KeyExpiry,
  KeyWriteResult,
  BatchDeleteTaskOptions,
  BatchTtlTaskOptions,
  CommandResult,
  ConnectionConfig,
  ConnectionOpened,
  DatabaseInfo,
  ExportKeysTaskOptions,
  HashFieldInitialTtl,
  HashFieldTtlOutcome,
  HashPage,
  HllInspect,
  ImportKeysTaskOptions,
  JsonArrayWindow,
  JsonEntry,
  JsonInput,
  JsonObjectKeys,
  JsonSegment,
  JsonTextBudget,
  KeyListResult,
  KeyMeta,
  KeyScanTaskOptions,
  ListPage,
  MemberPage,
  MemoryAnalysisTaskOptions,
  RedisText,
  ServerMemory,
  StreamAutoclaimResult,
  StreamConsumer,
  StreamDeleteOutcome,
  StreamFieldInput,
  StreamGroup,
  StreamNackMode,
  StreamPage,
  StreamPendingPage,
  StreamPendingQuery,
  StreamPendingSummary,
  StreamRefPolicy,
  StreamTrimStrategy,
  StringRange,
  SubscriptionTaskOptions,
  TaskStarted,
  TaskStatusSnapshot,
  TransientSecrets,
  TtlCondition,
  TtlMode,
  ValueRef,
  ZSetPage,
} from '@/types/ipc'

/* ── 会话 ─────────────────────────────────────────────── */

export function openConnection(config: ConnectionConfig): Promise<ConnectionOpened> {
  return call('redis_open_connection', { config })
}

export function openStoredConnection(
  connectionKey: string,
  db?: number,
  transientSecrets?: TransientSecrets,
): Promise<ConnectionOpened> {
  return call('redis_open_stored_connection', {
    connectionKey,
    db: db ?? null,
    transientSecrets: transientSecrets ?? null,
  })
}

export function closeConnection(connectionId: string): Promise<void> {
  return call('redis_close_connection', { connectionId })
}

/* ── 命令 ─────────────────────────────────────────────── */

/** CLI 标签页专用：整行文本由后端解析，引号规则见 services/cli.rs。 */
export function executeCli(connectionId: string, commandLine: string): Promise<CommandResult> {
  return call('redis_execute_cli', { connectionId, commandLine })
}

/*
 * 这里刻意**没有**通用的"发一条 Redis 命令"入口。
 *
 * v0.1 有 runCommand / executeCommand，于是整个应用的功能路径都从那里走，
 * 后端退化成透传管道：协议差异、分页语义、并发调度全泄漏进了 Vue 组件，
 * 只读守卫也因为同时要管 CLI 和功能路径而站错了位置。
 * 功能需求一律走上面按类型划分的语义化命令；CLI 走 executeCli。
 * 见 doc/backend/ipc-contract.md「不做」。
 */

/* ── Key ──────────────────────────────────────────────── */

export function createKey(connectionId: string, key: KeyId, value: CreateKeyValue, expiry: KeyExpiry): Promise<KeyWriteResult> {
  return call('redis_create_key', { connectionId, keyBase64: keyIdBase64(key), value, expiry })
}

export function keyExists(connectionId: string, key: KeyId): Promise<boolean> {
  return call('redis_key_exists', { connectionId, keyBase64: keyIdBase64(key) })
}

export function startCloneKey(sourceConnectionId: string, targetConnectionId: string, sourceKey: KeyId, targetKey: KeyId, expiry: KeyExpiry): Promise<TaskStarted> {
  return call('redis_start_clone_key', { sourceConnectionId, targetConnectionId, sourceKeyBase64: keyIdBase64(sourceKey), targetKeyBase64: keyIdBase64(targetKey), expiry })
}

/** `message` 换成按 `phase` 与 `error` 出的句子（`notices.ts`）。 */
export async function getCloneTask(taskId: string): Promise<CloneTaskSnapshot> {
  return localizeCloneSnapshot(await call<CloneTaskSnapshot>('redis_get_clone_task', { taskId }))
}

/**
 * 返回的每个 key 都带类型 —— 后端在同一次交互里 pipeline 了一批 TYPE。
 * `withTtl` 会再补一批 TTL，每 key 多一条命令，所以默认关闭，
 * 由「外观 → Key 树 → 显示 TTL 标记」决定。
 */
export function scanKeys(
  connectionId: string,
  cursor: string,
  pattern?: string | null,
  count?: number | null,
  withTtl = false,
): Promise<KeyListResult> {
  return call('redis_scan_keys', {
    connectionId,
    cursor,
    pattern: pattern ?? null,
    count: count ?? null,
    withTtl,
  })
}

/** Key 元信息头的全部字段，后端两批 pipeline 一次返回。 */
export function getKeyMeta(connectionId: string, key: KeyId): Promise<KeyMeta> {
  return call('redis_get_key_meta', { connectionId, keyBase64: keyIdBase64(key) })
}

/* ── 按类型取值 ───────────────────────────────────────
   每个类型一组命令，参数就是它真实的分页语义。
   RESP2/RESP3 的形状差异、集群路由都由后端吸收，这里不用管。 */

export function getStringValue(connectionId: string, key: KeyId): Promise<RedisText> {
  return call('redis_get_string_value', { connectionId, keyBase64: keyIdBase64(key) })
}

export function getHashEntries(
  connectionId: string,
  key: KeyId,
  cursor: string,
  pattern?: string | null,
  count?: number | null,
): Promise<HashPage> {
  return call('redis_get_hash_entries', {
    connectionId,
    keyBase64: keyIdBase64(key),
    cursor,
    pattern: pattern ?? null,
    count: count ?? null,
  })
}

export function getSetMembers(
  connectionId: string,
  key: KeyId,
  cursor: string,
  pattern?: string | null,
  count?: number | null,
): Promise<MemberPage> {
  return call('redis_get_set_members', {
    connectionId,
    keyBase64: keyIdBase64(key),
    cursor,
    pattern: pattern ?? null,
    count: count ?? null,
  })
}

/** 按下标分页 —— List 的插入顺序 SCAN 家族给不了。 */
export function getListRange(
  connectionId: string,
  key: KeyId,
  start: number,
  stop: number,
): Promise<ListPage> {
  return call('redis_get_list_range', { connectionId, keyBase64: keyIdBase64(key), start, stop })
}

/** 按下标分页 —— ZSet 的分数序同理。 */
export function getZSetRange(
  connectionId: string,
  key: KeyId,
  start: number,
  stop: number,
  rev = false,
): Promise<ZSetPage> {
  return call('redis_get_zset_range', { connectionId, keyBase64: keyIdBase64(key), start, stop, rev })
}

export function getStreamEntries(
  connectionId: string,
  key: KeyId,
  start: string,
  end: string,
  count?: number | null,
  rev = false,
): Promise<StreamPage> {
  return call('redis_get_stream_entries', {
    connectionId,
    keyBase64: keyIdBase64(key),
    start,
    end,
    count: count ?? null,
    rev,
  })
}

/**
 * `XINFO GROUPS`。组不存在或 key 已删时报 `redis.stream_no_group` / `redis.stream_key_missing`，
 * 下面三个读组详情的命令同样如此。只读会话也能读。
 */
export function getStreamGroups(connectionId: string, key: KeyId): Promise<StreamGroup[]> {
  return call('redis_get_stream_groups', { connectionId, keyBase64: keyIdBase64(key) })
}

/** `XINFO CONSUMERS`。`groupBase64` 是 `base64Of(group.name)`。 */
export function getStreamConsumers(
  connectionId: string,
  key: KeyId,
  groupBase64: string,
): Promise<StreamConsumer[]> {
  return call('redis_get_stream_consumers', { connectionId, keyBase64: keyIdBase64(key), groupBase64 })
}

/** `XPENDING key group` 的汇总：条数、ID 范围、每个消费者持有多少。 */
export function getStreamPendingSummary(
  connectionId: string,
  key: KeyId,
  groupBase64: string,
): Promise<StreamPendingSummary> {
  return call('redis_get_stream_pending_summary', { connectionId, keyBase64: keyIdBase64(key), groupBase64 })
}

/**
 * PEL 明细，按 ID 升序，ID 区间分页：续页的 `start` 是 `(` 加上一页的 `next`，后端换成相邻 ID
 * （5.x / 6.0 不认 `(`）；`next` 为 null 时读完了。`count` 1 … 1000。`minIdleMs` 由后端分批读出后筛，
 * 一次调用至多扫一万行，所以按它筛时页可能不满（甚至为空）而没读完。
 */
export function getStreamPending(
  connectionId: string,
  key: KeyId,
  groupBase64: string,
  query: StreamPendingQuery,
): Promise<StreamPendingPage> {
  return call('redis_get_stream_pending', {
    connectionId,
    keyBase64: keyIdBase64(key),
    groupBase64,
    query: {
      start: query.start,
      end: query.end,
      count: query.count,
      consumerBase64: query.consumerBase64 ?? null,
      minIdleMs: query.minIdleMs ?? null,
    },
  })
}

/* ── HyperLogLog（string 的子形态）────────────────────
   识别在 getKeyMeta 里（meta.hll 非空），这里只有取数与写入。
   原始字节视图复用 getStringValue，不另设入口。 */

/**
 * 估算基数（PFCOUNT）。对非 HLL 值服务端会报 WRONGTYPE ——
 * HllViewer 靠这个错误进入"只读原始字节"的回退态，不要在这层吞掉。
 */
export function getHllCount(connectionId: string, key: KeyId): Promise<number> {
  return call('redis_get_hll_count', { connectionId, keyBase64: keyIdBase64(key) })
}

/** 结构查看器的数据：头部字段 + 展开成 16,384 个值的寄存器数组。 */
export function inspectHll(connectionId: string, key: KeyId): Promise<HllInspect> {
  return call('redis_inspect_hll', { connectionId, keyBase64: keyIdBase64(key) })
}

/** PFADD。返回"基数是否变化"。元素是任意字节，一律 base64。 */
export function addHllElements(
  connectionId: string,
  key: KeyId,
  elementsBase64: string[],
): Promise<boolean> {
  return call('redis_add_hll_elements', { connectionId, keyBase64: keyIdBase64(key), elementsBase64 })
}

/* ── 位图（string 的查看模式）─────────────────────────
   读的是服务端原始字节，按窗口取、按位写，与截断契约无关。
   见 doc/frontend/bitmap-mode.md。 */

/** 位图的一个窗口：`STRLEN` + `GETRANGE`，`length` 上限 64 KiB。 */
export function getStringRange(
  connectionId: string,
  key: KeyId,
  offset: number,
  length: number,
): Promise<StringRange> {
  return call('redis_get_string_range', { connectionId, keyBase64: keyIdBase64(key), offset, length })
}

/**
 * 从 `startByte` 起找下一个值为 `bit` 的位。后端 1 MiB 一块发 `BITPOS`、每次最多扫 16 MiB，
 * 没找到时从 `scannedToByte` 接着找。
 */
export function bitpos(
  connectionId: string,
  key: KeyId,
  bit: 0 | 1,
  startByte: number,
): Promise<BitposResult> {
  return call('redis_bitpos', { connectionId, keyBase64: keyIdBase64(key), bit, startByte })
}

/** 不超过 1 MiB 的值的全量 `BITCOUNT`。更大的值走 `startBitcount`。 */
export function bitcount(connectionId: string, key: KeyId): Promise<number> {
  return call('redis_bitcount', { connectionId, keyBase64: keyIdBase64(key) })
}

/**
 * `SETBIT`，返回这一位的原值。原值与界面上显示的不一致，说明别人改过它。
 * offset 落在值之外会补零扩展 —— 要不要发由调用方判断（`extensionOf`）。
 */
export function setBit(
  connectionId: string,
  key: KeyId,
  offset: number,
  value: 0 | 1,
): Promise<0 | 1> {
  return call('redis_set_bit', { connectionId, keyBase64: keyIdBase64(key), offset, value })
}

/**
 * 按定位符重取一个完整的值，上限 8 MB。
 *
 * 分页里的 Hash 字段值与集合成员是按 64 KiB 截断的，而半截 gzip 跟半截
 * msgpack 一样解不开 —— 想解码就得先有完整字节。
 *
 * **只能由用户显式触发**（点抽屉横幅上的「加载完整值」），不是把分页的上限
 * 放大：一页 200 条各 8 MB 是 1.6 GB。见 doc/backend/ipc-contract.md「完整值重取」。
 */
export function getFullValue(connectionId: string, target: ValueRef): Promise<RedisText> {
  return call('redis_get_full_value', { connectionId, target })
}

/* ── JSON ─────────────────────────────────────────────
   定位符是路径段数组（`JsonSegment[]`），JSONPath 只在后端拼。
   读路径不用 MULTI、不用脚本：只读 ACL 用户两样都没有。见 doc/backend/json.md。 */

/** 单个节点（根是 `path: []`）。 */
export function getJsonNode(connectionId: string, key: KeyId, path: JsonSegment[]): Promise<JsonEntry> {
  return call('redis_json_node', { connectionId, keyBase64: keyIdBase64(key), path })
}

/**
 * 对象的字段名单。先按 `OBJLEN` 判宽度：超过默认门槛回 `tooWide`，不发 `OBJKEYS`；
 * `force` 是「仍然列出」，只在 `canForce` 时有用。
 */
export function getJsonObjectKeys(
  connectionId: string,
  key: KeyId,
  path: JsonSegment[],
  force = false,
): Promise<JsonObjectKeys> {
  return call('redis_json_object_keys', { connectionId, keyBase64: keyIdBase64(key), path, force })
}

/** 对象里一窗字段的明细，按名字取（不按位置），与 `namesBase64` 一一对齐。一次最多 500 个名字。 */
export function getJsonObjectWindow(
  connectionId: string,
  key: KeyId,
  path: JsonSegment[],
  namesBase64: string[],
): Promise<JsonEntry[]> {
  return call('redis_json_object_window', { connectionId, keyBase64: keyIdBase64(key), path, namesBase64 })
}

/** 数组从 `start` 起 `count` 项的明细（切片），`count` 最多 500。 */
export function getJsonArrayWindow(
  connectionId: string,
  key: KeyId,
  path: JsonSegment[],
  start: number,
  count: number,
): Promise<JsonArrayWindow> {
  return call('redis_json_array_window', { connectionId, keyBase64: keyIdBase64(key), path, start, count })
}

/** 子树「以文本编辑」的预检（根用 `KeyMeta.json.text`）。 */
export function getJsonTextBudget(connectionId: string, key: KeyId, path: JsonSegment[]): Promise<JsonTextBudget> {
  return call('redis_json_text_budget', { connectionId, keyBase64: keyIdBase64(key), path })
}

/**
 * 节点的 JSON 原文（服务端的紧凑形式）。**不截断**：截断的 JSON 不是 JSON，超过上限报 `redis.json_text_too_large`；
 * 含非 UTF-8 的字符串时是 base64，只读。
 */
export function getJsonText(connectionId: string, key: KeyId, path: JsonSegment[]): Promise<RedisText> {
  return call('redis_json_get_text', { connectionId, keyBase64: keyIdBase64(key), path })
}

/**
 * 写一个节点。`path: []` 是整份写回根路径：走脚本保留 TTL，并拒绝已不是 JSON 的 key；
 * 其余是 `JSON.SET … XX`。服务端回 nil 时后端回读判因（`json_key_changed` / `json_path_missing` / `json_not_written`）。
 */
export function setJsonValue(connectionId: string, key: KeyId, path: JsonSegment[], input: JsonInput): Promise<void> {
  return call('redis_json_set', { connectionId, keyBase64: keyIdBase64(key), path, input })
}

/**
 * 在对象 `path` 下新增字段：`JSON.SET … NX`，名字已被占用报 `redis.json_path_exists`，不覆盖。
 * 子路径写四家都保留 key 的 TTL，直接发，不用脚本。
 */
export function addJsonField(
  connectionId: string,
  key: KeyId,
  path: JsonSegment[],
  nameBase64: string,
  input: JsonInput,
): Promise<void> {
  return call('redis_json_add_field', { connectionId, keyBase64: keyIdBase64(key), path, nameBase64, input })
}

/** 在数组 `path` 的下标 `index` 前插入（`0 ≤ index ≤ len`）；`index` 为 null 是追加到末尾。 */
export function insertJsonArrayItem(
  connectionId: string,
  key: KeyId,
  path: JsonSegment[],
  index: number | null,
  input: JsonInput,
): Promise<void> {
  return call('redis_json_array_insert', { connectionId, keyBase64: keyIdBase64(key), path, index, input })
}

/** 删除一个节点。不能删根（`path: []`）：删根就是删 key，走现有的删除入口。 */
export function deleteJsonNode(connectionId: string, key: KeyId, path: JsonSegment[]): Promise<void> {
  return call('redis_json_delete', { connectionId, keyBase64: keyIdBase64(key), path })
}

/**
 * JSONPath 查询：用户手输的路径**原样**发 `JSON.GET key <path>`（同 `escapeGlob`「程序拼的转义，用户输的原样」）。
 * RedisJSON 不返回每个匹配项的路径，结果对不回树上的节点，所以只读；它是一份展示用的文本，
 * 超过上限就截断（`totalBytes` 非空）。语法错误等走 `redis.command_failed`，`detail` 是服务端原文。
 */
export function queryJson(connectionId: string, key: KeyId, jsonPath: string): Promise<RedisText> {
  return call('redis_json_query', { connectionId, keyBase64: keyIdBase64(key), jsonPath })
}

/** 面包屑与「复制路径」的路径文本：名字是 ASCII 标识符写 `.name`，否则写 `['…']`。不连服务端。 */
export function jsonDisplayPath(path: JsonSegment[]): Promise<string> {
  return call('redis_json_display_path', { path })
}

/* ── 写入 ─────────────────────────────────────────────
   值一律以 base64 字节传参：Redis 的值是任意字节，JSON 字符串装不下
   非 UTF-8 序列。用文本传参会让"把一个 gzip 值原样写回去"从一开始就不可能。
   只读拦截在后端入口按会话状态判断，不再靠命令名匹配。 */

export function setStringValue(
  connectionId: string,
  key: KeyId,
  valueBase64: string,
): Promise<void> {
  return call('redis_set_string_value', { connectionId, keyBase64: keyIdBase64(key), valueBase64 })
}

/**
 * 写字段值。不传 `ttl`：保留该字段原有的过期时间（后端按能力走 HSETEX KEEPTTL / 脚本）。
 * 传 `ttl`：值与过期时间一起原子写下，覆盖原有的过期时间 —— 新增字段时用。
 */
export function setHashField(
  connectionId: string,
  key: KeyId,
  fieldBase64: string,
  valueBase64: string,
  ttl?: HashFieldInitialTtl | null,
): Promise<void> {
  return call('redis_set_hash_field', {
    connectionId,
    keyBase64: keyIdBase64(key),
    fieldBase64,
    valueBase64,
    ttl: ttl ?? null,
  })
}

/**
 * 给若干字段设置或移除过期时间（HEXPIRE / HEXPIREAT / HPERSIST）。
 * `value`：relative 是秒数、absolute 是 unix 秒、persist 时为 null；`condition` 不能与 persist 同用。
 * 返回逐字段结局，顺序与 `fieldsBase64` 一致。
 */
export function setHashFieldTtl(
  connectionId: string,
  key: KeyId,
  fieldsBase64: string[],
  mode: TtlMode,
  value?: number | null,
  condition?: TtlCondition | null,
): Promise<HashFieldTtlOutcome[]> {
  return call('redis_set_hash_field_ttl', {
    connectionId,
    keyBase64: keyIdBase64(key),
    fieldsBase64,
    mode,
    value: value ?? null,
    condition: condition ?? null,
  })
}

/**
 * 字段改名：后端原子地删旧写新，新字段继承旧字段的到期时刻。不要拆成
 * `deleteHashFields` + `setHashField` —— 会丢字段 TTL，第二条失败还会丢字段。
 */
export function renameHashField(
  connectionId: string,
  key: KeyId,
  oldFieldBase64: string,
  newFieldBase64: string,
  valueBase64: string,
): Promise<void> {
  return call('redis_rename_hash_field', {
    connectionId,
    keyBase64: keyIdBase64(key),
    oldFieldBase64,
    newFieldBase64,
    valueBase64,
  })
}

export function deleteHashFields(
  connectionId: string,
  key: KeyId,
  fieldsBase64: string[],
): Promise<number> {
  return call('redis_delete_hash_fields', { connectionId, keyBase64: keyIdBase64(key), fieldsBase64 })
}

export function addSetMembers(
  connectionId: string,
  key: KeyId,
  membersBase64: string[],
): Promise<number> {
  return call('redis_add_set_members', { connectionId, keyBase64: keyIdBase64(key), membersBase64 })
}

export function deleteSetMembers(
  connectionId: string,
  key: KeyId,
  membersBase64: string[],
): Promise<number> {
  return call('redis_delete_set_members', { connectionId, keyBase64: keyIdBase64(key), membersBase64 })
}

export function setListItem(
  connectionId: string,
  key: KeyId,
  index: number,
  valueBase64: string,
): Promise<void> {
  return call('redis_set_list_item', { connectionId, keyBase64: keyIdBase64(key), index, valueBase64 })
}

export function pushListItem(
  connectionId: string,
  key: KeyId,
  valueBase64: string,
  tail: boolean,
): Promise<number> {
  return call('redis_push_list_item', { connectionId, keyBase64: keyIdBase64(key), valueBase64, tail })
}

/**
 * 按下标删除一个 List 元素。
 *
 * Redis 没有这个命令，后端用 Lua 把 `LSET` 哨兵 + `LREM` 包成原子操作。
 * v0.1 是前端分两条发的 —— 中间任何一次并发写都会让 LREM 删到别的元素上，
 * 而且用户永远不会知道。
 */
export function deleteListItem(connectionId: string, key: KeyId, index: number): Promise<boolean> {
  return call('redis_delete_list_item', { connectionId, keyBase64: keyIdBase64(key), index })
}

export function addZSetMember(
  connectionId: string,
  key: KeyId,
  memberBase64: string,
  score: string,
): Promise<void> {
  return call('redis_add_zset_member', { connectionId, keyBase64: keyIdBase64(key), memberBase64, score })
}

export function deleteZSetMembers(
  connectionId: string,
  key: KeyId,
  membersBase64: string[],
): Promise<number> {
  return call('redis_delete_zset_members', { connectionId, keyBase64: keyIdBase64(key), membersBase64 })
}

/**
 * XADD。`id` 是 `*` 或完整的 `<ms>-<seq>`；返回新条目的 ID。
 * 显式 ID 不大于 `last-generated-id` 时后端报翻译过的错误，原样展示即可。
 */
export function addStreamEntry(
  connectionId: string,
  key: KeyId,
  id: string,
  fields: StreamFieldInput[],
): Promise<string> {
  return call('redis_stream_add', { connectionId, keyBase64: keyIdBase64(key), id, fields })
}

/** XDEL。一次最多 10,000 个 ID；返回实际删除数（不存在的不计）。 */
export function deleteStreamEntries(connectionId: string, key: KeyId, ids: string[]): Promise<number> {
  return call('redis_stream_delete', { connectionId, keyBase64: keyIdBase64(key), ids })
}

/**
 * XACK：把这些消息从组的 PEL 移除。返回实际确认数，不在 PEL 里的不计。
 * 组或 key 不存在时服务端回 0 而不报错，调用方确认后重读组表才认得出来。
 * ID 上限与分块同 `deleteStreamEntries`；中途失败报 `redis.stream_ack_partial`。
 */
export function ackStreamPending(
  connectionId: string,
  key: KeyId,
  groupBase64: string,
  ids: string[],
): Promise<number> {
  return call('redis_stream_ack', { connectionId, keyBase64: keyIdBase64(key), groupBase64, ids })
}

/**
 * XCLAIM … JUSTID：认领给 `consumerBase64`（不存在会被建出来），不递增投递次数。
 * 只认领闲置至少 `minIdleMs` 的；返回认领到的 ID。组或 key 不存在报 `redis.stream_no_group`，
 * 中途失败报 `redis.stream_claim_partial`。
 */
export function claimStreamPending(
  connectionId: string,
  key: KeyId,
  groupBase64: string,
  consumerBase64: string,
  minIdleMs: number,
  ids: string[],
): Promise<string[]> {
  return call('redis_stream_claim', { connectionId, keyBase64: keyIdBase64(key), groupBase64, consumerBase64, minIdleMs, ids })
}

/**
 * XAUTOCLAIM … JUSTID：从 `start`（从头是 `'0-0'`）起扫组的 PEL，把闲置至少 `minIdleMs` 的认领给
 * `consumerBase64`（不存在会被建出来），不递增投递次数。至多认领 `limit` 条（上限 10000），一次调用的轮数有上限；
 * `next` 不是 `'0-0'` 时从它接着做。依赖能力 xautoclaim。组或 key 不存在报 `redis.stream_no_group`，
 * 中途失败报 `redis.stream_autoclaim_partial`。
 */
export function autoclaimStreamPending(
  connectionId: string,
  key: KeyId,
  groupBase64: string,
  consumerBase64: string,
  minIdleMs: number,
  start: string,
  limit: number,
): Promise<StreamAutoclaimResult> {
  return call('redis_stream_autoclaim', { connectionId, keyBase64: keyIdBase64(key), groupBase64, consumerBase64, minIdleMs, start, limit })
}

/**
 * XNACK：把这些消息放回组的 PEL、清掉持有者、最后投递时间置 0，投递次数按 `mode` 改。
 * 返回放回的条数，不在 PEL 里的不计。依赖能力 xnack。ID 上限与分块同 `ackStreamPending`；
 * 组或 key 不存在报 `redis.stream_no_group`，中途失败报 `redis.stream_nack_partial`。
 */
export function nackStreamPending(
  connectionId: string,
  key: KeyId,
  groupBase64: string,
  ids: string[],
  mode: StreamNackMode,
): Promise<number> {
  return call('redis_stream_nack', { connectionId, keyBase64: keyIdBase64(key), groupBase64, ids, mode })
}

/**
 * XACKDEL：在这个组里确认这些消息，并按 `policy` 删除条目。逐 ID 回结局，顺序同 `ids`。
 * 组或 key 不存在时不报错、全是 `missing`，调用方确认后重读组表才认得出来。依赖能力 xackdel。
 * ID 上限与分块同 `ackStreamPending`；中途失败报 `redis.stream_ack_delete_partial`。
 */
export function ackDeleteStreamPending(
  connectionId: string,
  key: KeyId,
  groupBase64: string,
  ids: string[],
  policy: StreamRefPolicy,
): Promise<StreamDeleteOutcome[]> {
  return call('redis_stream_ack_delete', { connectionId, keyBase64: keyIdBase64(key), groupBase64, ids, policy })
}

/**
 * XDELEX：按 `policy` 删除条目。逐 ID 回结局，顺序同 `ids`。依赖能力 streamRefPolicy。
 * ID 上限与分块同 `deleteStreamEntries`；中途失败报 `redis.stream_delete_ex_partial`。
 */
export function deleteStreamEntriesByPolicy(
  connectionId: string,
  key: KeyId,
  ids: string[],
  policy: StreamRefPolicy,
): Promise<StreamDeleteOutcome[]> {
  return call('redis_stream_delete_ex', { connectionId, keyBase64: keyIdBase64(key), ids, policy })
}

/**
 * XGROUP CREATE（不带 MKSTREAM）。`startId`：`$` 只收以后的新消息，`0` 把现有的全部消息投递给这个组，
 * 完整 ID 从它之后开始。组名不能为空（`redis.stream_invalid_group`）；重名报 `redis.stream_group_exists`，
 * key 不存在报 `redis.stream_key_missing`。
 */
export function createStreamGroup(
  connectionId: string,
  key: KeyId,
  groupBase64: string,
  startId: string,
): Promise<void> {
  return call('redis_stream_create_group', { connectionId, keyBase64: keyIdBase64(key), groupBase64, startId })
}

/** XGROUP DESTROY，组连同 PEL 一起丢弃。返回组是否存在过：已不在时为 `false`，不报错。 */
export function destroyStreamGroup(connectionId: string, key: KeyId, groupBase64: string): Promise<boolean> {
  return call('redis_stream_destroy_group', { connectionId, keyBase64: keyIdBase64(key), groupBase64 })
}

/**
 * XGROUP SETID：改组的 last-delivered-id。`id` 是 `$`、`0` 或完整 ID；不动 PEL。
 * 组不存在报 `redis.stream_no_group`，key 不存在报 `redis.stream_key_missing`。
 */
export function setStreamGroupId(connectionId: string, key: KeyId, groupBase64: string, id: string): Promise<void> {
  return call('redis_stream_set_group_id', { connectionId, keyBase64: keyIdBase64(key), groupBase64, id })
}

/** XGROUP DELCONSUMER。返回随之从 PEL 抹掉的待确认数；消费者已不在时为 0。 */
export function deleteStreamConsumer(
  connectionId: string,
  key: KeyId,
  groupBase64: string,
  consumerBase64: string,
): Promise<number> {
  return call('redis_stream_delete_consumer', { connectionId, keyBase64: keyIdBase64(key), groupBase64, consumerBase64 })
}

/**
 * XTRIM。`threshold`：`maxLen` 是非负整数的十进制串，`minId` 是 Stream ID。
 * `minId` 依赖能力 `xtrimMinId`；`policy` 为 null 时不写（同 `keepRef`），给了就依赖能力 `xtrimRefPolicy`。
 * 返回删除数（`acked` 下只算真正删掉的）。
 */
export function trimStream(
  connectionId: string,
  key: KeyId,
  strategy: StreamTrimStrategy,
  threshold: string,
  approximate: boolean,
  policy: StreamRefPolicy | null = null,
): Promise<number> {
  return call('redis_stream_trim', { connectionId, keyBase64: keyIdBase64(key), strategy, threshold, approximate, policy })
}

/** 三种模式对应 PERSIST / EXPIRE / EXPIREAT，见 doc/frontend/ttl.md「三个模式直接对应三条命令」。 */
export function setKeyTtl(
  connectionId: string,
  key: KeyId,
  mode: TtlMode,
  value?: number | null,
): Promise<void> {
  return call('redis_set_key_ttl', { connectionId, keyBase64: keyIdBase64(key), mode, value: value ?? null })
}

export function renameKey(connectionId: string, key: KeyId, newKey: KeyId): Promise<void> {
  return call('redis_rename_key', { connectionId, keyBase64: keyIdBase64(key), newKeyBase64: keyIdBase64(newKey) })
}

export function deleteKeys(connectionId: string, keys: readonly KeyId[]): Promise<number> {
  return call('redis_delete_keys', { connectionId, keysBase64: keys.map((key) => keyIdBase64(key)) })
}

/* ── 会话级信息 ───────────────────────────────────────── */

/**
 * DB 列表。CONFIG GET databases 拿不到时后端自己退回 INFO keyspace 推断 ——
 * v0.1 这条回退链在前端，它需要知道"CONFIG 可能被只读守卫拒掉"这件后端的事。
 */
export function getDatabaseList(connectionId: string): Promise<DatabaseInfo[]> {
  return call('redis_get_database_list', { connectionId })
}

export function getServerMemory(connectionId: string): Promise<ServerMemory> {
  return call('redis_get_server_memory', { connectionId })
}

/* ── 任务 ─────────────────────────────────────────────── */

/* 任务快照的 `message` 一律换成按 `notice` 出的句子（`notices.ts`）。 */

export async function cancelTask(taskId: string): Promise<TaskStatusSnapshot> {
  return localizeTaskSnapshot(await call<TaskStatusSnapshot>('redis_cancel_task', { taskId }))
}

export async function getTaskStatus(taskId: string): Promise<TaskStatusSnapshot> {
  return localizeTaskSnapshot(await call<TaskStatusSnapshot>('redis_get_task_status', { taskId }))
}

/**
 * 暂停 / 恢复一个任务（窗口隐藏时暂停、显示时恢复；目前只有扫描任务在页间检查）。
 * 暂停是运行时标志而不是新的任务状态 —— 返回的快照 status 不会因此改变，
 * 恢复后任务从当前游标继续。见 doc/backend/tasks.md「扫到底的扫描任务」。
 */
export async function setTaskPaused(taskId: string, paused: boolean): Promise<TaskStatusSnapshot> {
  return localizeTaskSnapshot(await call<TaskStatusSnapshot>('redis_set_task_paused', { taskId, paused }))
}

/**
 * 扫到底的任务：key 经 redis://task-progress 流式回传，事件项自带 keyType
 * （withTtl 开着时 TTL 同批），与 scanKeys 的 KeyEntry 同一契约。
 */
export function startLoadAllKeys(
  connectionId: string,
  options: KeyScanTaskOptions,
): Promise<TaskStarted> {
  return call('redis_start_load_all_keys', { connectionId, options })
}

/** 与 startLoadAllKeys 同一条管线，只是任务类型不同（search_keys）。 */
export function startSearchKeys(
  connectionId: string,
  options: KeyScanTaskOptions,
): Promise<TaskStarted> {
  return call('redis_start_search_keys', { connectionId, options })
}

export function startBatchDelete(
  connectionId: string,
  options: BatchDeleteTaskOptions,
): Promise<TaskStarted> {
  return call('redis_start_batch_delete', { connectionId, options })
}

/**
 * 批量设置 TTL。
 *
 * 它是 task 而不是语义化命令：长耗时、可取消、带进度。
 * 语义化命令里刻意没有它 —— 那一层是「一个用户动作 = 一个命令」的映射，
 * 往里面塞一个「批量」，这条线就松了。
 * 见 doc/backend/ipc-contract.md「一个用户动作一个命令」。
 */
export function startBatchTtl(
  connectionId: string,
  options: BatchTtlTaskOptions,
): Promise<TaskStarted> {
  return call('redis_start_batch_ttl', { connectionId, options })
}

/**
 * 内存分析走任务管线：它要扫遍模式命中的整个 keyspace，长耗时、可取消、带进度。
 * 只覆盖已加载行的逐 key 读数在 Key 浏览器的分析模式里（`redis_get_key_meta`）。
 */
export function startMemoryAnalysis(
  connectionId: string,
  options: MemoryAnalysisTaskOptions,
): Promise<TaskStarted> {
  return call('redis_start_memory_analysis', { connectionId, options })
}

/**
 * 位图全量计数的任务形态：1 MiB 一块 `BITCOUNT`，可取消、报进度。
 * 结果在完成事件的 `bitCount` 条目里；`failed > 0` 时计数不完整。
 */
export function startBitcount(connectionId: string, key: KeyId): Promise<TaskStarted> {
  return call('redis_start_bitcount', { connectionId, keyBase64: keyIdBase64(key) })
}

export function startMonitor(connectionId: string): Promise<TaskStarted> {
  return call('redis_start_monitor', { connectionId })
}

export function startSubscription(
  connectionId: string,
  options: SubscriptionTaskOptions,
): Promise<TaskStarted> {
  return call('redis_start_subscription', { connectionId, options })
}

/**
 * 从导出的 CSV 逐行 RESTORE。`replace: false`（默认）时目标已存在的 key 记「已跳过」，
 * 即 processed - succeeded - failed；失败摘要带行号与服务端原因。
 * 只读会话下后端拒绝启动。见 doc/backend/tasks.md「导入 Key」。
 */
export function startImportKeys(
  connectionId: string,
  options: ImportKeysTaskOptions,
): Promise<TaskStarted> {
  return call('redis_start_import_keys', { connectionId, options })
}

export function startImportCommands(connectionId: string, filePath: string): Promise<TaskStarted> {
  return call('redis_start_import_commands', { connectionId, filePath })
}

/**
 * 导出 Key 到 CSV。作用范围与批量对话框同形（显式列表 / 模式）；边扫边写到
 * `<outputPath>.part`，完成才改名，取消或失败不留文件。
 * 进度口径见 doc/backend/tasks.md「导出」。
 */
export function startExportKeys(
  connectionId: string,
  options: ExportKeysTaskOptions,
): Promise<TaskStarted> {
  return call('redis_start_export_keys', { connectionId, options })
}
