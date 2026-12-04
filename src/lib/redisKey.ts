import type { RedisText } from '@/types/ipc'
import { base64FromText, bytesFromBase64 } from './redisText'

/**
 * key 名在前端的身份。
 *
 * Redis 的 key 是任意字节，IPC 上是 `RedisText`（doc/backend/ipc-contract.md「写入参数是字节」）。
 * 前端拿 key 做身份的地方很多 —— 标签页去重、树的节点路径与展开 / 选中集合、会话里的 key 列表、
 * 失效标灰 —— 对象没法直接放进 `Set`、也没法 `===`，所以另用一个便宜的单射把它压成字符串：
 *
 * - 文本、且不以 `\0` 开头 → 原文（绝大多数 key，零开销）
 * - 文本、以 `\0` 开头 → `'\0t'` + 原文
 * - 二进制 → `'\0b'` + base64
 *
 * 以 `\0` 开头的身份只可能是 `\0t…` 或 `\0b…`，其余都是原文，所以不会撞车；而且可逆
 * （`keyFromId`），身份本身就带着全部字节，用不着在旁边再存一份。
 *
 * **身份不是显示文本，也不是命令参数。** 显示用 `keyLabel`，发命令用 `keyIdBase64`。
 * 品牌类型挡的是反方向：一个普通字符串（用户输入、显示文本）不能直接当身份用，
 * 必须过 `textKeyId` —— 否则一个恰好以 `\0b` 开头的输入会被当成二进制 key 解码。
 */
declare const keyIdBrand: unique symbol
export type KeyId = string & { readonly [keyIdBrand]: true }

const TEXT_TAG = '\0t'
const BINARY_TAG = '\0b'

/*
 * `fatal` 才会在非法序列上抛错；默认模式会静默塞 U+FFFD。
 * `ignoreBOM` 不能省：默认每次 decode 都剥掉开头的 U+FEFF，而这里是逐字符、逐段解码的 ——
 * 单独一个 `EF BB BF` 会解成空串，以它开头的段会少一个字符，切段就落错文件夹。
 */
const STRICT_UTF8 = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true })
const UTF8 = new TextEncoder()

export function keyId(key: RedisText): KeyId {
  if (key.base64 !== null) return (BINARY_TAG + key.base64) as KeyId
  return textKeyId(key.text ?? '')
}

/** 用户输入或文本前缀 → 身份。 */
export function textKeyId(text: string): KeyId {
  return (text.charCodeAt(0) === 0 ? TEXT_TAG + text : text) as KeyId
}

export function isBinaryKey(id: KeyId): boolean {
  return id.startsWith(BINARY_TAG)
}

/** 文本 key 的原文；二进制 key 为 null。 */
export function keyIdText(id: KeyId): string | null {
  if (id.charCodeAt(0) !== 0) return id
  if (id.startsWith(TEXT_TAG)) return id.slice(TEXT_TAG.length)
  return null
}

export function keyFromId(id: KeyId): RedisText {
  const text = keyIdText(id)
  if (text !== null) return { text, base64: null, totalBytes: null }
  return { text: null, base64: id.slice(BINARY_TAG.length), totalBytes: null }
}

/** 发命令用：IPC 上的 `keyBase64`。 */
export function keyIdBase64(id: KeyId): string {
  const text = keyIdText(id)
  return text === null ? id.slice(BINARY_TAG.length) : base64FromText(text)
}

export function keyIdBytes(id: KeyId): Uint8Array {
  const text = keyIdText(id)
  return text === null ? bytesFromBase64(id.slice(BINARY_TAG.length)) : UTF8.encode(text)
}

/* ── 显示 ─────────────────────────────────────────────── */

function hex(byte: number): string {
  return `\\x${byte.toString(16).padStart(2, '0')}`
}

/** 控制字符（C0 与 DEL）放进界面里要么不可见、要么把行撑乱，一律转义。 */
function isControl(code: number): boolean {
  return code < 0x20 || code === 0x7f
}

function escapeChar(char: string): string {
  const code = char.codePointAt(0)
  // 空串原样返回：给它编一个码位（比如 0）就会显示出一个不存在的 `\x00`
  if (code === undefined) return ''
  if (char === '\\') return '\\\\'
  return isControl(code) ? hex(code) : char
}

/** 从 `bytes[at]` 起的一个合法 UTF-8 序列的长度；不合法为 0。拒绝过长编码与代理区。 */
function utf8SequenceLength(bytes: Uint8Array, at: number): number {
  const lead = bytes[at]
  if (lead < 0x80) return 1
  let length: number
  let min: number
  let max = 0xbf
  if (lead >= 0xc2 && lead <= 0xdf) {
    length = 2
    min = 0x80
  } else if (lead >= 0xe0 && lead <= 0xef) {
    length = 3
    min = lead === 0xe0 ? 0xa0 : 0x80
    if (lead === 0xed) max = 0x9f
  } else if (lead >= 0xf0 && lead <= 0xf4) {
    length = 4
    min = lead === 0xf0 ? 0x90 : 0x80
    if (lead === 0xf4) max = 0x8f
  } else {
    return 0
  }
  if (at + length > bytes.length) return 0
  if (bytes[at + 1] < min || bytes[at + 1] > max) return 0
  for (let i = 2; i < length; i += 1) {
    if (bytes[at + i] < 0x80 || bytes[at + i] > 0xbf) return 0
  }
  return length
}

/**
 * 字节 → 显示文本：合法 UTF-8 的片段原样显示，非法字节与控制字符写成 `\xNN`，
 * `\` 本身写成 `\\`，免得与转义混淆。
 *
 * 不照搬 redis-cli 把所有非 ASCII 都转义的写法：`订单:\xff` 比 `\xe8\xae\xa2\xe5\x8d\x95:\xff` 好认。
 */
export function bytesLabel(bytes: Uint8Array): string {
  let out = ''
  let at = 0
  while (at < bytes.length) {
    const length = utf8SequenceLength(bytes, at)
    if (length === 0) {
      out += hex(bytes[at])
      at += 1
      continue
    }
    out += escapeChar(STRICT_UTF8.decode(bytes.subarray(at, at + length)))
    at += length
  }
  return out
}

/**
 * 文本原样显示就会与转义写法混淆的地方：控制字符（C0 与 DEL），以及本身就长得像转义的片段
 * `\\` 与 `\xNN`（十六进制大小写都算）。
 */
const NEEDS_ESCAPE = /[\x00-\x1f\x7f]|\\(?:\\|x[0-9a-fA-F]{2})/

/**
 * 文本的显示文本：不含 `NEEDS_ESCAPE` 就原样显示，否则整体按 `bytesLabel` 的写法转义。
 * `C:\temp` 原样显示，不会凭空变成 `C:\\temp`。
 *
 * 原样与转义两条规则并存而不撞车，靠的是这个「当且仅当」：转义写法里一定有 `\xNN`
 * （来自控制字符或非法字节）或 `\\`（来自反斜杠），原样显示的文本两者都没有，所以两边不会相等；
 * 转义写法本身对字节是单射。于是全部 key 的显示文本互不相同，「二进制」小标是补充而不是唯一的区分。
 *
 * Key 树对每个文本段调用一次（十万级），所以直接逐字符转义，不过 `TextEncoder`；
 * 对合法文本，结果与 `bytesLabel(它的 UTF-8 字节)` 相同。
 */
export function textLabel(text: string): string {
  if (!NEEDS_ESCAPE.test(text)) return text
  let out = ''
  for (const char of text) out += escapeChar(char)
  return out
}

/**
 * key 名的显示文本。标签页标题、元信息头、确认框、Key 浏览器与内存分析的行一律用它；
 * 树里按段显示，文本段用 `textLabel`，与它同一条规则。
 */
export function keyLabel(id: KeyId): string {
  const text = keyIdText(id)
  return text === null ? bytesLabel(keyIdBytes(id)) : textLabel(text)
}

/**
 * 显示文本不是原文：二进制 key，或走了转义的文本 key。这时复制显示文本贴到别处还原不出字节，
 * 菜单另给「复制为 base64」。
 */
export function keyLabelEscaped(id: KeyId): boolean {
  const text = keyIdText(id)
  return text === null || NEEDS_ESCAPE.test(text)
}

/* ── 前缀与切段 ──────────────────────────────────────── */

function startsWithBytes(bytes: Uint8Array, prefix: Uint8Array): boolean {
  if (prefix.length > bytes.length) return false
  for (let i = 0; i < prefix.length; i += 1) if (bytes[i] !== prefix[i]) return false
  return true
}

/**
 * key 是否以一个文本前缀开头，按字节比 —— 与服务端 `MATCH <转义后的前缀>*` 同一口径，
 * `user:` 前缀下的二进制 key `user:\xff` 也算。
 */
export function keyHasPrefix(id: KeyId, prefix: string): boolean {
  const text = keyIdText(id)
  if (text !== null) return text.startsWith(prefix)
  return startsWithBytes(keyIdBytes(id), UTF8.encode(prefix))
}

export interface KeySplit {
  /** 文本段。文件夹由它们拼出来，所以文件夹前缀永远是文本。 */
  segments: string[]
  /**
   * 二进制 key 从第一个非法 UTF-8 段起剩下的部分（含其后的分隔符），整体成为一片叶子，
   * 这里是它的显示文本。文本 key 为 null，叶子就是最后一个文本段。
   */
  binaryTail: string | null
}

/**
 * 按分隔符切段（doc/frontend/key-tree.md「切段：文件夹永远是文本」）。
 *
 * 二进制 key 同样按分隔符的字节切，但**一旦某段不是合法 UTF-8，从这一段起剩下的部分整体成为一片叶子**：
 * `user:\xff\xfe:1` 落在 `user` 文件夹下，叶子名是 `\xff\xfe:1`；前缀本身就是二进制的 key 落在根上。
 * 这样文件夹前缀永远是文本，从前缀拼 MATCH 模式、文件夹内搜索、前缀权威都不用认字节。
 */
export function splitKey(id: KeyId, separator: string): KeySplit {
  const text = keyIdText(id)
  if (text !== null) {
    return { segments: separator ? text.split(separator) : [text], binaryTail: null }
  }
  const bytes = keyIdBytes(id)
  const segments: string[] = []
  if (separator) {
    const sep = UTF8.encode(separator)
    let start = 0
    for (let at = 0; at + sep.length <= bytes.length; ) {
      if (!startsWithBytes(bytes.subarray(at), sep)) {
        at += 1
        continue
      }
      const segment = decodeSegment(bytes.subarray(start, at))
      if (segment === null) break
      segments.push(segment)
      start = at + sep.length
      at = start
    }
    return { segments, binaryTail: bytesLabel(bytes.subarray(start)) }
  }
  return { segments, binaryTail: bytesLabel(bytes) }
}

function decodeSegment(bytes: Uint8Array): string | null {
  try {
    return STRICT_UTF8.decode(bytes)
  } catch {
    return null
  }
}
