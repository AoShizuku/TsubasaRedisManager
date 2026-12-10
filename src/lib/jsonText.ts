import { prettyJson } from './redisValue'
import { bytesFromBase64, bytesOf, isBinaryText } from './redisText'
import type { RedisText } from '@/types/ipc'

/**
 * JSON 文本的几个纯函数：在原文里找顶层字段的键、把后端报的行列换成编辑器的位置、
 * 把含非 UTF-8 的原文解成能显示的文本。
 *
 * 都按词法走，**不 `JSON.parse`**：parse 会丢掉键的原文写法（`é` 还是 `é`）、合并重复键，
 * 而这里要的恰恰是「原文里的哪一段」。思路同 `prettyJson`：字符串整段跳过，只看括号、逗号与冒号。
 * 见 doc/frontend/json-viewer.md「无法按路径访问的节点」。
 */

/** 文本里的一段，UTF-16 下标，左闭右开。 */
export interface TextRange {
  start: number
  end: number
}

/** 编辑器的位置：行列都从 1 起，列按 UTF-16 码元（Monaco 的口径）。 */
export interface TextPosition {
  line: number
  column: number
}

/*
 * 非严格：非法字节换成 U+FFFD，用来显示含非 UTF-8 字符串的文档（只读）与比较名字。
 * `ignoreBOM`：开头的 U+FEFF 是名字的一部分，不能被当成字节序标记吃掉。
 */
const LOSSY_UTF8 = new TextDecoder('utf-8', { ignoreBOM: true })

/** 原文的显示文本：UTF-8 原样；含非 UTF-8 时按 UTF-8 解，非法字节显示成 U+FFFD（调用方要把它当只读）。 */
export function lossyText(value: RedisText): string {
  if (value.text !== null) return value.text
  return value.base64 !== null ? LOSSY_UTF8.decode(bytesFromBase64(value.base64)) : ''
}

const ESCAPES: Readonly<Record<string, string>> = {
  '"': '"',
  '\\': '\\',
  '/': '/',
  b: '\b',
  f: '\f',
  n: '\n',
  r: '\r',
  t: '\t',
}

/** 从 `at` 处的引号起跳过一个字符串，返回闭引号之后的下标。合法 JSON 里反斜杠后面总还有一个字符。 */
function skipString(text: string, at: number): number {
  let i = at + 1
  while (i < text.length && text[i] !== '"') i += text[i] === '\\' ? 2 : 1
  return i + 1
}

/**
 * 从 `at` 处的引号起读一个字符串并解掉转义。`\uXXXX` 逐个码元拼接，所以代理对（`😀`）
 * 拼出来就是那个字符。不合法（转义不认识、没有闭引号）返回 null。
 */
function readString(text: string, at: number): { value: string; end: number } | null {
  let out = ''
  let i = at + 1
  let chunk = i
  while (i < text.length) {
    const ch = text[i]
    if (ch === '"') return { value: out + text.slice(chunk, i), end: i + 1 }
    if (ch !== '\\') {
      i += 1
      continue
    }
    out += text.slice(chunk, i)
    const escape = text[i + 1]
    if (escape === 'u') {
      const hex = text.slice(i + 2, i + 6)
      if (!/^[0-9a-fA-F]{4}$/.test(hex)) return null
      out += String.fromCharCode(parseInt(hex, 16))
      i += 6
    } else {
      const mapped = escape === undefined ? undefined : ESCAPES[escape]
      if (mapped === undefined) return null
      out += mapped
      i += 2
    }
    chunk = i
  }
  return null
}

/**
 * 在一份 JSON 文本里找根对象的某个字段的**键**（含引号的那一段）。
 *
 * - 只认深度 1、处在键位置上的字符串：更深层的同名键、值里出现的同样文字都不算。
 * - 名字按字节给，按 UTF-8 解码后与解掉转义的键逐码元比较；不做 Unicode 归一，首尾空白也是名字的一部分。
 * - 根不是对象、找不到、文本不合法都返回 null。
 */
export function locateTopLevelKey(text: string, name: Uint8Array): TextRange | null {
  const target = LOSSY_UTF8.decode(name)
  let depth = 0
  let rootIsObject = false
  /** 深度 1 上下一个字符串是键：根对象刚打开、或刚过一个逗号 */
  let expectKey = false
  let i = 0
  while (i < text.length) {
    const ch = text[i]
    if (ch === '"') {
      if (depth === 1 && rootIsObject && expectKey) {
        const key = readString(text, i)
        if (!key) return null
        if (key.value === target) return { start: i, end: key.end }
        expectKey = false
        i = key.end
      } else {
        i = skipString(text, i)
      }
      continue
    }
    if (ch === '{' || ch === '[') {
      depth += 1
      if (depth === 1) {
        rootIsObject = ch === '{'
        expectKey = rootIsObject
      }
    } else if (ch === '}' || ch === ']') {
      depth -= 1
      // 根已经合上：后面没有它的字段了
      if (depth <= 0) return null
    } else if (ch === ',' && depth === 1 && rootIsObject) {
      expectKey = true
    }
    i += 1
  }
  return null
}

/** UTF-16 下标 → 编辑器的行列。 */
export function positionAt(text: string, offset: number): TextPosition {
  const end = Math.max(0, Math.min(offset, text.length))
  let line = 1
  let lineStart = 0
  for (let i = 0; i < end; i += 1) {
    if (text.charCodeAt(i) === 10) {
      line += 1
      lineStart = i + 1
    }
  }
  return { line, column: end - lineStart + 1 }
}

/** 编辑器的行列 → UTF-16 下标（`positionAt` 的反过来），超出就夹到行尾、文本末尾。文本框选中出错的位置用。 */
export function offsetOf(text: string, position: TextPosition): number {
  let lineStart = 0
  for (let line = 1; line < position.line; line += 1) {
    const next = text.indexOf('\n', lineStart)
    if (next < 0) return text.length
    lineStart = next + 1
  }
  const lineEnd = text.indexOf('\n', lineStart)
  const end = lineEnd < 0 ? text.length : lineEnd
  return Math.min(end, lineStart + Math.max(0, position.column - 1))
}

function codePointBytes(codePoint: number): number {
  if (codePoint < 0x80) return 1
  if (codePoint < 0x800) return 2
  // 孤立的代理码元编码时会换成 U+FFFD，也是 3 个字节
  if (codePoint < 0x10000) return 3
  return 4
}

/**
 * 后端报的位置 → 编辑器的行列。后端校验的是发出去的 UTF-8 字节，列是那一行里的**字节**数（从 1 起），
 * 而编辑器的列是 UTF-16 码元：一行里有中文时两者不同。超出那一行就落在行尾。
 */
export function positionFromByteColumn(text: string, line: number, byteColumn: number): TextPosition {
  let lineStart = 0
  let current = 1
  while (current < line) {
    const next = text.indexOf('\n', lineStart)
    if (next < 0) break
    lineStart = next + 1
    current += 1
  }
  const lineEnd = text.indexOf('\n', lineStart)
  const lineText = text.slice(lineStart, lineEnd < 0 ? text.length : lineEnd)
  let bytes = 0
  let column = 1
  for (const char of lineText) {
    if (bytes >= byteColumn - 1) break
    bytes += codePointBytes(char.codePointAt(0) ?? 0)
    column += char.length
  }
  return { line: current, column }
}

/**
 * 一段文本按 UTF-8 编码的字节数，与 `TextEncoder` 一致（孤立的代理码元按 U+FFFD 算 3 个字节），
 * 但不分配缓冲：编辑器里每敲一个字就要量一次，文本可以有 8 MB。
 */
export function utf8Length(text: string): number {
  let bytes = 0
  for (let i = 0; i < text.length; i += 1) {
    const code = text.charCodeAt(i)
    if (code < 0x80) bytes += 1
    else if (code < 0x800) bytes += 2
    else if (code >= 0xd800 && code <= 0xdbff && (text.charCodeAt(i + 1) & 0xfc00) === 0xdc00) {
      bytes += 4
      i += 1
    } else bytes += 3
  }
  return bytes
}

/** 一份 JSON 原文怎么显示（查询结果）：排版过的文本、是不是截断过、有没有非 UTF-8 的字节。 */
export interface JsonTextPresentation {
  text: string
  /** 截断时取回的与完整的字节数；没截断为 null */
  truncated: { shown: number; total: number } | null
  /** 含非 UTF-8 的字节：按 UTF-8 显示，非法字节成了 U+FFFD */
  binary: boolean
}

/**
 * 服务端回的一份 JSON 原文 → 显示。没截断时按「打开时格式化」设置用 `prettyJson` 排版（只动空白、不 `JSON.parse` 往返）；
 * 截断的不排版：截断的 JSON 不是合法 JSON，`prettyJson` 也排不了，照原样显示并写明「显示前 N / 共 M」。
 */
export function presentJsonText(raw: RedisText, format: boolean): JsonTextPresentation {
  const text = lossyText(raw)
  const truncated = raw.totalBytes !== null ? { shown: bytesOf(raw).length, total: raw.totalBytes } : null
  return {
    text: !truncated && format ? (prettyJson(text) ?? text) : text,
    truncated,
    binary: isBinaryText(raw),
  }
}
