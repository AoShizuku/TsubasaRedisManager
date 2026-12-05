// 界面文案不许写死在代码里：src/ 的 .vue / .ts 与 src-tauri/src/ 的 .rs 中，
// 字符串字面量、模板文本、属性值里出现中文就失败。注释不管。
//
//   node scripts/dev/check-i18n.mjs                 检查（并入 npm run check）
//   node scripts/dev/check-i18n.mjs --list [路径…]   列出命中的文案，迁移时用来找漏网的
//
// 文案一律进 src/i18n/，后端只给 code 与参数。见 doc/frontend/i18n.md「检查脚本」。
//
// 用 TypeScript 与 vue/compiler-sfc 的真解析器而不是正则：正则分不清注释里的引号、
// 模板里嵌套的 `${}`、除号与正则字面量，误报漏报都会有。Rust 没有现成的解析器，
// 用一个只认注释、字符串、字符字面量的小词法器。

import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import ts from 'typescript'
import { parse as parseSfc } from 'vue/compiler-sfc'

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..')
const HAN = /[㐀-鿿豈-﫿　-〿！-～]/

/**
 * 迁移期间尚未抽取文案的文件。每批迁移完把对应的行删掉；文件里已经没有中文却还在这里，
 * 检查同样失败，名单只会变短。全部迁完后连同这套机制一起删掉。
 *
 * 按批次分组、组间空行隔开：各批在各自的分支上删行，合并时互不冲突。
 */
const PENDING = new Set([
  // 后端结构化
  'src-tauri/src/error.rs',
  'src-tauri/src/services/capabilities.rs',
  'src-tauri/src/services/values.rs',
  'src-tauri/src/services/key_write.rs',
  'src-tauri/src/services/clone_task.rs',
  'src-tauri/src/services/task.rs',
  'src/api/invoke.ts',
  'src/App.vue',

  // sidebar 与 Key 浏览器
  'src/components/sidebar/KeyTree.vue',
  'src/components/sidebar/Sidebar.vue',
  'src/components/sidebar/sidebarRows.ts',
  'src/components/browser/KeyBrowserTab.vue',

  // 连接、新建 / 克隆、批量、TTL 对话框
  'src/components/dialogs/ConnectionDialog.vue',
  'src/components/dialogs/connectionDraft.ts',
  'src/components/dialogs/KeyWriteDialog.vue',
  'src/components/dialogs/KeyBytesInput.vue',
  'src/components/dialogs/ByteRowsEditor.vue',
  'src/lib/keyCreation.ts',
  'src/components/dialogs/BatchTtlDialog.vue',
  'src/components/dialogs/BatchDeleteDialog.vue',
  'src/components/dialogs/KeyScopePicker.vue',
  'src/components/dialogs/HashFieldTtlDialog.vue',
  'src/components/dialogs/HashFieldAddDialog.vue',
  'src/components/keys/viewers/HashFieldTtlCell.vue',
  'src/components/keys/TtlChip.vue',
  'src/components/keys/TtlModePicker.vue',
  'src/lib/ttl.ts',
  'src/lib/hashFieldTtl.ts',

  // 值查看器
  'src/components/keys/KeyTab.vue',
  'src/components/keys/viewers/StringViewer.vue',
  'src/components/keys/viewers/HashViewer.vue',
  'src/components/keys/viewers/ListViewer.vue',
  'src/components/keys/viewers/SetViewer.vue',
  'src/components/keys/viewers/ZSetViewer.vue',
  'src/components/keys/viewers/ValueDrawer.vue',
  'src/components/keys/viewers/ValuePreview.vue',
  'src/components/keys/viewers/CodecPicker.vue',
  'src/components/keys/viewers/CollectionToolbar.vue',
  'src/components/keys/viewers/HllViewer.vue',
  'src/components/keys/viewers/BitmapView.vue',
  'src/lib/bitmap.ts',
  'src/lib/codecs.ts',
  'src/lib/keyTypes.ts',

  // Stream：消息
  'src/components/keys/viewers/StreamViewer.vue',
  'src/components/dialogs/StreamAddDialog.vue',
  'src/components/dialogs/StreamTrimDialog.vue',
  'src/components/dialogs/StreamDeleteDialog.vue',
  'src/lib/streamWrite.ts',

  // Stream：消费组
  'src/components/keys/viewers/StreamGroupsPanel.vue',
  'src/components/dialogs/StreamGroupCreateDialog.vue',
  'src/components/dialogs/StreamGroupSetIdDialog.vue',
  'src/components/dialogs/StreamClaimDialog.vue',
  'src/components/dialogs/StreamAutoclaimDialog.vue',
  'src/components/dialogs/StreamNackDialog.vue',
  'src/components/dialogs/StreamAckDeleteDialog.vue',
  'src/components/dialogs/StreamConsumerPicker.vue',
  'src/lib/streamGroups.ts',

  // 格式化与 codec 诊断
  'src/lib/format.ts',
  'src/lib/redisText.ts',
  'src/lib/codec/chain.ts',
  'src/lib/codec/index.ts',
  'src/lib/codec/render.ts',
  'src/lib/codec/java.ts',
  'src/lib/codec/pickle.ts',
  'src/lib/codec/php.ts',
  'src/lib/codec/protobuf.ts',
  'src/lib/codec/msgpack.ts',

  // shell、store 与实时标签页
  'src/components/shell/StatusBar.vue',
  'src/components/shell/TabBar.vue',
  'src/components/shell/TitleBar.vue',
  'src/components/shell/useShortcuts.ts',
  'src/components/main/IdleState.vue',
  'src/components/main/MainArea.vue',
  'src/components/ui/ConfirmDialog.vue',
  'src/components/ui/Dlg.vue',
  'src/components/ui/PromptDialog.vue',
  'src/components/ui/Toasts.vue',
  'src/components/ui/VirtualTable.vue',
  'src/stores/tabs.ts',
  'src/stores/clones.ts',
  'src/stores/sessions.ts',
  'src/stores/ui.ts',
  'src/stores/tasks.ts',
  'src/components/cli/CliTab.vue',
  'src/components/stream/MemoryTab.vue',
  'src/components/stream/MonitorTab.vue',
  'src/components/stream/PubSubTab.vue',
  'src/components/stream/useTaskStream.ts',

  // 设置、导入导出
  'src/components/dialogs/SettingsDialog.vue',
  'src/components/dialogs/ImportDialog.vue',
  'src/components/dialogs/ExportDialog.vue',
  'src/lib/transfer.ts',
])

/* ── 收集 ─────────────────────────────────────────────── */

function walk(dir, out = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name)
    if (entry.isDirectory()) walk(full, out)
    else out.push(full)
  }
  return out
}

function rel(file) {
  return path.relative(ROOT, file).split(path.sep).join('/')
}

function sourceFiles() {
  const front = walk(path.join(ROOT, 'src')).filter((file) => {
    const name = rel(file)
    if (!/\.(vue|ts)$/.test(name) || name.endsWith('.d.ts')) return false
    if (/\.test\.ts$/.test(name)) return false
    return !name.startsWith('src/i18n/')
  })
  const back = walk(path.join(ROOT, 'src-tauri', 'src')).filter((file) => file.endsWith('.rs'))
  return [...front, ...back]
}

/* ── TypeScript ───────────────────────────────────────── */

const LITERAL_KINDS = new Set([
  ts.SyntaxKind.StringLiteral,
  ts.SyntaxKind.NoSubstitutionTemplateLiteral,
  ts.SyntaxKind.TemplateHead,
  ts.SyntaxKind.TemplateMiddle,
  ts.SyntaxKind.TemplateTail,
  ts.SyntaxKind.JsxText,
])

/** `lineOffset` 是代码片段在原文件里起始行的前一行，片段的第 1 行对应 `lineOffset + 1`。 */
function scanTs(code, lineOffset, hits) {
  const source = ts.createSourceFile('x.ts', code, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS)
  const visit = (node) => {
    if (LITERAL_KINDS.has(node.kind)) {
      const text = node.getText(source)
      if (HAN.test(text)) {
        const { line } = source.getLineAndCharacterOfPosition(node.getStart(source))
        hits.push({ line: lineOffset + line + 1, text })
      }
    }
    ts.forEachChild(node, visit)
  }
  visit(source)
}

/* ── Vue SFC ──────────────────────────────────────────── */

const NODE_ELEMENT = 1
const NODE_TEXT = 2
const NODE_INTERPOLATION = 5
const PROP_ATTRIBUTE = 6
const PROP_DIRECTIVE = 7

function scanExpression(content, line, hits) {
  // 包一层括号才能把 `{ a: 1 }` 这类表达式当表达式解析；多行表达式按首行近似定位
  const local = []
  scanTs(`(${content})`, 0, local)
  for (const hit of local) hits.push({ line: line + hit.line - 1, text: hit.text })
}

function scanTemplateNode(node, hits) {
  if (node.type === NODE_TEXT) {
    if (HAN.test(node.content)) hits.push({ line: node.loc.start.line, text: node.content.trim() })
    return
  }
  if (node.type === NODE_INTERPOLATION) {
    scanExpression(node.content.content, node.content.loc.start.line, hits)
    return
  }
  if (node.type !== NODE_ELEMENT) return
  for (const prop of node.props) {
    if (prop.type === PROP_ATTRIBUTE && prop.value && HAN.test(prop.value.content)) {
      hits.push({ line: prop.loc.start.line, text: `${prop.name}="${prop.value.content}"` })
    }
    if (prop.type === PROP_DIRECTIVE && prop.exp) {
      scanExpression(prop.exp.content, prop.exp.loc.start.line, hits)
    }
  }
  for (const child of node.children) scanTemplateNode(child, hits)
}

function scanVue(code, hits) {
  const { descriptor, errors } = parseSfc(code, { sourceMap: false, ignoreEmpty: false })
  if (errors.length) throw new Error(String(errors[0]))
  if (descriptor.template?.ast) {
    for (const child of descriptor.template.ast.children) scanTemplateNode(child, hits)
  }
  for (const block of [descriptor.script, descriptor.scriptSetup]) {
    if (block) scanTs(block.content, block.loc.start.line - 1, hits)
  }
}

/* ── Rust ─────────────────────────────────────────────── */

const IDENT = /[A-Za-z0-9_]/

/**
 * 只认注释、字符串（含 raw / byte）、字符字面量与生命周期，够用来定位字符串里的中文。
 * `#[cfg(test)]` 修饰的那一项（通常是 `mod tests { … }`）整个跳过：测试断言里的中文不是界面文案。
 */
function scanRust(code, hits) {
  let i = 0
  let line = 1
  let skipNextItem = false
  let depth = 0
  let skipUntilDepth = -1
  const n = code.length

  const advance = (to) => {
    for (; i < to; i += 1) if (code[i] === '\n') line += 1
  }
  const record = (start, end, startLine) => {
    const text = code.slice(start, end)
    if (skipUntilDepth < 0 && HAN.test(text)) hits.push({ line: startLine, text: text.split('\n')[0] })
  }

  while (i < n) {
    const c = code[i]
    const next = code[i + 1]
    if (c === '/' && next === '/') {
      const end = code.indexOf('\n', i)
      advance(end < 0 ? n : end)
      continue
    }
    if (c === '/' && next === '*') {
      let nest = 0
      while (i < n) {
        if (code[i] === '/' && code[i + 1] === '*') {
          nest += 1
          advance(i + 2)
        } else if (code[i] === '*' && code[i + 1] === '/') {
          nest -= 1
          advance(i + 2)
          if (nest === 0) break
        } else advance(i + 1)
      }
      continue
    }
    // raw 字符串：r"…"、r#"…"#、br"…"、cr"…"
    const rawMatch = (c === 'r' || c === 'b' || c === 'c') && /^(?:b|c)?r(#*)"/.exec(code.slice(i, i + 260))
    if (rawMatch && (i === 0 || !IDENT.test(code[i - 1]))) {
      const startLine = line
      const close = `"${rawMatch[1]}`
      const bodyStart = i + rawMatch[0].length
      const end = code.indexOf(close, bodyStart)
      const stop = end < 0 ? n : end + close.length
      record(bodyStart, end < 0 ? n : end, startLine)
      advance(stop)
      continue
    }
    if (c === '"' || ((c === 'b' || c === 'c') && next === '"' && (i === 0 || !IDENT.test(code[i - 1])))) {
      const startLine = line
      let j = c === '"' ? i + 1 : i + 2
      while (j < n && code[j] !== '"') j += code[j] === '\\' ? 2 : 1
      record(i, j + 1, startLine)
      advance(j + 1)
      continue
    }
    if (c === "'") {
      // 字符字面量 'x' / '\n' / '\u{4e2d}'；否则是生命周期 'a
      if (next === '\\') {
        const end = code.indexOf("'", i + 3)
        advance(end + 1)
        continue
      }
      const cp = code.codePointAt(i + 1)
      const width = cp !== undefined && cp > 0xffff ? 2 : 1
      if (code[i + 1 + width] === "'") {
        record(i, i + 2 + width, line)
        advance(i + 2 + width)
        continue
      }
      advance(i + 1)
      continue
    }
    if (c === '#' && code.startsWith('#[cfg(test)]', i)) {
      skipNextItem = true
      advance(i + '#[cfg(test)]'.length)
      continue
    }
    if (c === '{') {
      if (skipNextItem && skipUntilDepth < 0) {
        skipUntilDepth = depth
        skipNextItem = false
      }
      depth += 1
    } else if (c === '}') {
      depth -= 1
      if (depth === skipUntilDepth) skipUntilDepth = -1
    } else if (c === ';' && skipNextItem && skipUntilDepth < 0) {
      skipNextItem = false
    }
    advance(i + 1)
  }
}

/* ── 入口 ─────────────────────────────────────────────── */

function scanFile(file) {
  const code = fs.readFileSync(file, 'utf8').replace(/\r\n/g, '\n')
  const hits = []
  if (file.endsWith('.vue')) scanVue(code, hits)
  else if (file.endsWith('.ts')) scanTs(code, 0, hits)
  else scanRust(code, hits)
  return hits
}

const args = process.argv.slice(2)

if (args[0] === '--list') {
  const only = args.slice(1).map((arg) => rel(path.resolve(arg)))
  let total = 0
  for (const file of sourceFiles()) {
    const name = rel(file)
    if (only.length && !only.some((prefix) => name === prefix || name.startsWith(`${prefix}/`))) continue
    for (const hit of scanFile(file)) {
      total += 1
      console.log(`${name}:${hit.line}  ${hit.text.replace(/\s+/g, ' ').slice(0, 160)}`)
    }
  }
  console.log(`\n${total} 处`)
  process.exit(0)
}

const problems = []
const seen = new Set()
for (const file of sourceFiles()) {
  const name = rel(file)
  seen.add(name)
  const hits = scanFile(file)
  if (PENDING.has(name)) {
    if (!hits.length) problems.push(`${name}: 已经没有写死的中文，从 check-i18n.mjs 的 PENDING 里删掉这一行`)
    continue
  }
  for (const hit of hits) {
    problems.push(`${name}:${hit.line}: 写死的中文文案，移进 src/i18n/ —— ${hit.text.replace(/\s+/g, ' ').slice(0, 120)}`)
  }
}
for (const name of PENDING) {
  if (!seen.has(name)) problems.push(`${name}: 文件不存在，从 check-i18n.mjs 的 PENDING 里删掉这一行`)
}

if (problems.length) {
  console.error(problems.join('\n'))
  console.error(`\ncheck-i18n：${problems.length} 处问题。见 doc/frontend/i18n.md「检查脚本」。`)
  process.exit(1)
}
console.log(`check-i18n：通过（待迁移 ${PENDING.size} 个文件）`)
