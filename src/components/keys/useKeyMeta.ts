import { ref } from 'vue'
import { getKeyMeta } from '@/api/redis'
import { toFault, type AppFault } from '@/api/invoke'
import type { KeyId } from '@/lib/redisKey'
import type { HllMeta, JsonMeta } from '@/types/ipc'

/**
 * Key 的元信息。
 *
 * 一次 `redis_get_key_meta` 拿回全部字段。v0.1 这里串行发 TYPE / TTL / <size> /
 * OBJECT ENCODING / MEMORY USAGE / CLUSTER KEYSLOT 六条命令，每打开一个标签页
 * 跑一遍；协议知识与并发编排都在渲染进程里。见 doc/architecture.md「前后端分层」。
 *
 * memory / encoding / slot 为空是**正常情况**而不是错误：命令可能被 ACL 或
 * rename-command 挡掉、槽位只有集群才有。后端已经用 Option 表达了这一点，
 * 这里照实显示为空即可。
 */
export function useKeyMeta(sessionId: string, key: KeyId) {
  const type = ref<string | null>(null)
  const ttl = ref<number | null>(null)
  const size = ref<number | null>(null)
  const encoding = ref<string | null>(null)
  const memory = ref<number | null>(null)
  const slot = ref<number | null>(null)
  /** 非空 = HLL 子形态（string 且带合法 HYLL 头），KeyTab 据此换查看器 */
  const hll = ref<HllMeta | null>(null)
  /** 非空 = JSON 且读得出根的种类；元信息头的大小量词随它变 */
  const json = ref<JsonMeta | null>(null)
  /** TYPE 返回 none 或 TTL 返回 -2：key 已经不在了，不要继续显示一张陈旧的表 */
  const missing = ref(false)
  const loading = ref(false)
  const error = ref<AppFault | null>(null)

  /**
   * 请求序号：只采纳最后一次发出的请求。触发源不止一个（窗口聚焦、倒计时归零、
   * keyspace 版本号、写后刷新），先发的响应后到就会把读数打回旧值。
   */
  let seq = 0

  async function refresh() {
    const mine = ++seq
    loading.value = true
    error.value = null
    try {
      const meta = await getKeyMeta(sessionId, key)
      if (mine !== seq) return
      type.value = meta.keyType
      ttl.value = meta.ttl
      size.value = meta.size
      encoding.value = meta.encoding
      memory.value = meta.memory
      slot.value = meta.slot
      hll.value = meta.hll
      json.value = meta.json
      missing.value = meta.keyType === null || meta.ttl === -2
    } catch (e) {
      if (mine === seq) error.value = toFault(e)
    } finally {
      if (mine === seq) loading.value = false
    }
  }

  return { type, ttl, size, encoding, memory, slot, hll, json, missing, loading, error, refresh }
}
