import { describe, expect, it } from 'vitest'
import {
  addOpened,
  applyArrayWindow,
  applyFilter,
  applyObjectKeys,
  applyObjectWindow,
  ARRAY_BLOCK,
  buildLayout,
  childRef,
  createTreeState,
  drawerValueOf,
  dropSubtree,
  entryOf,
  FetchTracker,
  fetchItems,
  FILTER_MIN_FIELDS,
  filterNames,
  indexChildKey,
  jsonNameLabel,
  jsonPreview,
  nameChildKey,
  nameId,
  OBJECT_WINDOW_LIMIT,
  openContainer,
  planFetches,
  refOfRow,
  ROOT_KEY,
  ROOT_REF,
  segmentOf,
  setEntry,
  STRING_PREVIEW_CHARS,
  trimCache,
  entryCost,
  openName,
  refOfTrail,
  removeObjectField,
  shiftArray,
  shiftRef,
  siblingAfterRemoval,
  type ArrayContainer,
  type JsonNodeRef,
  type JsonTreeLayout,
  type JsonTreeState,
  type ObjectContainer,
} from './jsonTree'
import type { JsonEntry, JsonValue, RedisText } from '@/types/ipc'

const text = (value: string): RedisText => ({ text: value, base64: null, totalBytes: null })
const binary = (base64: string): RedisText => ({ text: null, base64, totalBytes: null })
const ok = (value: JsonValue): JsonEntry => ({ state: 'ok', value })
const obj = (len: number) => ok({ kind: 'object', len })
const arr = (len: number) => ok({ kind: 'array', len })
const str = (value: string) => ok({ kind: 'string', bytes: new TextEncoder().encode(value).length, value: text(value) })

let seq = 0
const next = () => (seq += 1)

/** 根是对象、名单已列出 */
function rootObject(names: string[]): { state: JsonTreeState; root: ObjectContainer } {
  const state = createTreeState()
  setEntry(state, null, null, obj(names.length), next())
  const root = openContainer(state, ROOT_REF, { kind: 'object', len: names.length }) as ObjectContainer
  applyObjectKeys(root, { status: 'listed', len: names.length, names: names.map(text) })
  return { state, root }
}

function rootArray(len: number): { state: JsonTreeState; root: ArrayContainer } {
  const state = createTreeState()
  setEntry(state, null, null, arr(len), next())
  const root = openContainer(state, ROOT_REF, { kind: 'array', len }) as ArrayContainer
  return { state, root }
}

const nameRef = (parent: JsonNodeRef, name: string) => childRef(parent, { name: text(name) })

/** 行序列的文字快照：缩进 + 名字 + 状态；辅助行写成 <种类>。 */
function render(layout: JsonTreeLayout): string[] {
  const out: string[] = []
  for (let index = 0; index < layout.count; index += 1) {
    const row = layout.rowAt(index)
    if (!row) throw new Error(`no row at ${index}`)
    const pad = '  '.repeat(row.depth)
    if (row.kind !== 'node') {
      out.push(`${pad}<${row.kind}>`)
      continue
    }
    const name = !row.step ? '$' : 'index' in row.step ? `[${row.step.index}]` : row.step.name.text
    const state = row.entry === undefined ? '?' : row.entry.state === 'ok' ? row.entry.value.kind : row.entry.state
    out.push(`${pad}${name}:${state}${row.expanded ? ' -' : ''}`)
  }
  return out
}

/** 每个节点行都能用 indexOf 找回自己的行号。 */
function expectIndexRoundTrip(layout: JsonTreeLayout) {
  for (let index = 0; index < layout.count; index += 1) {
    const row = layout.rowAt(index)
    if (row?.kind === 'node') expect(layout.indexOf(refOfRow(row))).toBe(index)
  }
}

describe('节点键与身份', () => {
  it('无前缀码：丢一棵子树不误伤名字相似的兄弟', () => {
    const state = createTreeState()
    setEntry(state, null, null, obj(9), next())
    openContainer(state, ROOT_REF, { kind: 'object', len: 9 })
    const names = ['a', 'ab', 'n1:a', '1:a', '', 'i0;', 'a;']
    const refs = names.map((name) => nameRef(ROOT_REF, name))
    for (const ref of refs) openContainer(state, ref, { kind: 'object', len: 1 })
    const a = refs[0]
    const nested = [nameRef(a, 'x'), childRef(a, { index: 3 })]
    for (const ref of nested) openContainer(state, ref, { kind: 'array', len: 1 })

    dropSubtree(state, a.key)

    for (const ref of [a, ...nested]) {
      expect(state.containers.has(ref.key)).toBe(false)
      expect(state.expanded.has(ref.key)).toBe(false)
    }
    for (const ref of refs.slice(1)) expect(state.containers.has(ref.key)).toBe(true)
    expect(state.containers.has(ROOT_KEY)).toBe(true)
  })

  it('名字段与下标段的键不会相撞', () => {
    expect(nameChildKey('', '3')).not.toBe(indexChildKey('', 3))
    expect(nameChildKey('', 'i3;')).not.toBe(indexChildKey('', 3))
    expect(nameChildKey('', '')).toBe('n0:')
  })

  it('文本名的身份就是原文，二进制名带 base64；发给后端的段一律是字节的 base64', () => {
    expect(nameId(text('user'))).toBe('user')
    expect(nameId(binary('/w=='))).not.toBe(nameId(text('/w==')))
    expect(segmentOf({ name: text('中') })).toEqual({ name: '5Lit' })
    expect(segmentOf({ name: binary('/w==') })).toEqual({ name: '/w==' })
    expect(segmentOf({ index: 7 })).toEqual({ index: 7 })
  })

  it('childRef 同时给出路径段与面包屑', () => {
    const ref = childRef(nameRef(ROOT_REF, 'a.b'), { index: 2 })
    expect(ref.path).toEqual([{ name: 'YS5i' }, { index: 2 }])
    expect(ref.trail).toEqual([{ name: text('a.b') }, { index: 2 }])
    expect(ref.parentKey).toBe(nameChildKey('', 'a.b'))
    expect(ref.childId).toBe(2)
  })
})

describe('jsonNameLabel', () => {
  it('与 key 名同一套转义：控制字符与反斜杠转义写法可见，其余原样', () => {
    expect(jsonNameLabel(text('a\tb'))).toBe('a\\x09b')
    expect(jsonNameLabel(text('a\u0000'))).toBe('a\\x00')
    expect(jsonNameLabel(text('C:\\temp'))).toBe('C:\\temp')
    expect(jsonNameLabel(text('@type'))).toBe('@type')
    expect(jsonNameLabel(text('中文'))).toBe('中文')
    expect(jsonNameLabel(text(''))).toBe('')
  })

  it('非 UTF-8 的名字按字节写成 \\xNN', () => {
    expect(jsonNameLabel(binary('Yf8='))).toBe('a\\xff')
  })
})

describe('buildLayout', () => {
  it('还没读到根：没有行', () => {
    expect(buildLayout(createTreeState()).count).toBe(0)
  })

  it('根是标量：只有一行', () => {
    const state = createTreeState()
    setEntry(state, null, null, str('hello'), next())
    const layout = buildLayout(state)
    expect(render(layout)).toEqual(['$:string'])
    expect(layout.indexOf(ROOT_REF)).toBe(0)
  })

  it('嵌套展开：子容器的段紧跟在它自己那一行后面，行号与 indexOf 互逆', () => {
    const { state, root } = rootObject(['a', 'b', 'c'])
    applyObjectWindow(state, root, [text('a'), text('b'), text('c')], [arr(3), str('x'), obj(2)], next())
    openContainer(state, nameRef(ROOT_REF, 'a'), { kind: 'array', len: 3 })
    const c = openContainer(state, nameRef(ROOT_REF, 'c'), { kind: 'object', len: 2 }) as ObjectContainer

    expect(render(buildLayout(state))).toEqual([
      '$:object -',
      '  a:array -',
      '    [0]:?',
      '    [1]:?',
      '    [2]:?',
      '  b:string',
      '  c:object -',
      '    <loading>',
    ])

    applyObjectKeys(c, { status: 'listed', len: 2, names: [text('x'), text('y')] })
    const layout = buildLayout(state)
    expect(render(layout)).toEqual([
      '$:object -',
      '  a:array -',
      '    [0]:?',
      '    [1]:?',
      '    [2]:?',
      '  b:string',
      '  c:object -',
      '    x:?',
      '    y:?',
    ])
    expectIndexRoundTrip(layout)
  })

  it('折叠后子树不占行，但容器状态留着，再展开不用重取', () => {
    const { state, root } = rootObject(['a', 'b'])
    applyObjectWindow(state, root, [text('a'), text('b')], [arr(2), str('x')], next())
    const a = nameRef(ROOT_REF, 'a')
    openContainer(state, a, { kind: 'array', len: 2 })
    state.expanded.delete(a.key)
    expect(render(buildLayout(state))).toEqual(['$:object -', '  a:array', '  b:string'])
    expect(state.containers.has(a.key)).toBe(true)
  })

  it('空容器不能展开，展开标记留着也不出子行', () => {
    const { state, root } = rootObject(['e'])
    applyObjectWindow(state, root, [text('e')], [arr(0)], next())
    state.expanded.add(nameRef(ROOT_REF, 'e').key)
    expect(render(buildLayout(state))).toEqual(['$:object -', '  e:array'])
  })

  it('深层嵌套里的 indexOf：前面兄弟展开的段要算进去', () => {
    const { state, root } = rootArray(5)
    applyArrayWindow(state, root, 0, { len: 5, entries: [arr(2), str('s'), arr(3), str('t'), obj(1)] }, next())
    const first = childRef(ROOT_REF, { index: 0 })
    const third = childRef(ROOT_REF, { index: 2 })
    const firstC = openContainer(state, first, { kind: 'array', len: 2 }) as ArrayContainer
    openContainer(state, third, { kind: 'array', len: 3 })
    applyArrayWindow(state, firstC, 0, { len: 2, entries: [arr(1), str('u')] }, next())
    openContainer(state, childRef(first, { index: 0 }), { kind: 'array', len: 1 })

    const layout = buildLayout(state)
    expect(render(layout)).toEqual([
      '$:array -',
      '  [0]:array -',
      '    [0]:array -',
      '      [0]:?',
      '    [1]:string',
      '  [1]:string',
      '  [2]:array -',
      '    [0]:?',
      '    [1]:?',
      '    [2]:?',
      '  [3]:string',
      '  [4]:object',
    ])
    expectIndexRoundTrip(layout)
    expect(layout.indexOf(childRef(third, { index: 1 }))).toBe(8)
  })

  it('祖先折叠时子节点不可见', () => {
    const { state, root } = rootArray(1)
    applyArrayWindow(state, root, 0, { len: 1, entries: [arr(2)] }, next())
    const first = childRef(ROOT_REF, { index: 0 })
    openContainer(state, first, { kind: 'array', len: 2 })
    state.expanded.delete(ROOT_KEY)
    const layout = buildLayout(state)
    expect(layout.count).toBe(1)
    expect(layout.indexOf(childRef(first, { index: 1 }))).toBe(-1)
    expect(layout.indexOf(first)).toBe(-1)
  })

  it('名单够长时头部出筛选行；筛掉的子节点连同展开的子树一起不显示', () => {
    const names = Array.from({ length: FILTER_MIN_FIELDS }, (_, index) => `field${index}`)
    const { state, root } = rootObject(names)
    applyObjectWindow(state, root, [text('field1'), text('field2')], [arr(1), arr(1)], next())
    openContainer(state, nameRef(ROOT_REF, 'field1'), { kind: 'array', len: 1 })
    openContainer(state, nameRef(ROOT_REF, 'field2'), { kind: 'array', len: 1 })

    let layout = buildLayout(state)
    expect(layout.rowAt(1)?.kind).toBe('filter')
    expect(layout.count).toBe(1 + 1 + FILTER_MIN_FIELDS + 2)

    root.filter = 'FIELD2'
    applyFilter(root)
    layout = buildLayout(state)
    // field2、field20…field29
    expect(render(layout).slice(0, 5)).toEqual(['$:object -', '  <filter>', '  field2:array -', '    [0]:?', '  field20:?'])
    expect(layout.count).toBe(1 + 1 + 11 + 1)
    expect(layout.indexOf(nameRef(ROOT_REF, 'field1'))).toBe(-1)
    expectIndexRoundTrip(layout)

    root.filter = ''
    applyFilter(root)
    expect(buildLayout(state).count).toBe(1 + 1 + FILTER_MIN_FIELDS + 2)
  })

  it('名单少于门槛不出筛选行', () => {
    const { state } = rootObject(['a'])
    expect(render(buildLayout(state))).toEqual(['$:object -', '  a:?'])
  })

  it('宽对象：头部是说明行，按名称打开的字段挂在下面，不重复挂', () => {
    const state = createTreeState()
    setEntry(state, null, null, obj(80_000), next())
    const root = openContainer(state, ROOT_REF, { kind: 'object', len: 80_000 }) as ObjectContainer
    applyObjectKeys(root, { status: 'tooWide', len: 80_000, canForce: true })
    expect(render(buildLayout(state))).toEqual(['$:object -', '  <wide>'])

    addOpened(state, root, text('k'), str('v'), next())
    addOpened(state, root, text('k'), obj(3), next())
    addOpened(state, root, text('j'), str('w'), next())
    const layout = buildLayout(state)
    expect(render(layout)).toEqual(['$:object -', '  <wide>', '  k:object', '  j:string'])
    expectIndexRoundTrip(layout)

    // 仍然列出之后按完整名单显示，打开过的不再单独挂
    applyObjectKeys(root, { status: 'listed', len: 2, names: [text('j'), text('k')] })
    expect(render(buildLayout(state))).toEqual(['$:object -', '  j:string', '  k:object'])
  })

  it('名单读取失败与窗口读取失败各占一行头部', () => {
    const { state, root } = rootObject(['a'])
    root.windowError = 'boom'
    expect(render(buildLayout(state))).toEqual(['$:object -', '  <windowError>', '  a:?'])

    root.listing = { status: 'error', message: 'nope' }
    expect(render(buildLayout(state))).toEqual(['$:object -', '  <listError>', '  <windowError>'])
  })
})

describe('setEntry', () => {
  it('节点变了种类或不再是 ok：展开过的子树整棵丢掉', () => {
    const { state, root } = rootObject(['a', 'b'])
    applyObjectWindow(state, root, [text('a'), text('b')], [arr(2), obj(1)], next())
    const a = nameRef(ROOT_REF, 'a')
    const b = nameRef(ROOT_REF, 'b')
    const aC = openContainer(state, a, { kind: 'array', len: 2 }) as ArrayContainer
    openContainer(state, b, { kind: 'object', len: 1 })
    applyArrayWindow(state, aC, 0, { len: 2, entries: [obj(1), str('x')] }, next())
    openContainer(state, childRef(a, { index: 0 }), { kind: 'object', len: 1 })

    setEntry(state, ROOT_KEY, nameId(text('a')), str('now a string'), next())
    expect([...state.containers.keys()].filter((key) => key.startsWith(a.key))).toEqual([])
    expect(state.expanded.has(a.key)).toBe(false)

    setEntry(state, ROOT_KEY, nameId(text('b')), { state: 'missing' }, next())
    expect(state.containers.has(b.key)).toBe(false)
    expect(entryOf(state, b)).toEqual({ state: 'missing' })
  })

  it('还是同一种容器：子树留着，数组长度跟着更新', () => {
    const { state, root } = rootArray(3)
    expect(root.len).toBe(3)
    setEntry(state, null, null, arr(7), next())
    expect(state.containers.get(ROOT_KEY)).toBe(root)
    expect(root.len).toBe(7)
  })

  it('父容器已经不在：什么都不做', () => {
    const state = createTreeState()
    setEntry(state, 'n1:x', 'y', str('v'), next())
    expect(state.containers.size).toBe(0)
  })
})

describe('数组长度与窗口', () => {
  it('以序号最新的请求为准：先发后到的不能把长度改回去，越界的尾巴不算数', () => {
    const { state, root } = rootArray(10)
    const older = next()
    const newer = next()
    applyArrayWindow(state, root, 0, { len: 5, entries: [str('a'), str('b'), str('c'), str('d'), str('e')] }, newer)
    expect(root.len).toBe(5)

    applyArrayWindow(state, root, 0, { len: 10, entries: Array.from({ length: 10 }, () => str('old')) }, older)
    expect(root.len).toBe(5)
    expect(root.entries.has(7)).toBe(false)
    expect(buildLayout(state).count).toBe(6)
  })

  it('变短时越界的明细与展开过的子树一起丢掉', () => {
    const { state, root } = rootArray(10)
    applyArrayWindow(state, root, 0, { len: 10, entries: Array.from({ length: 10 }, () => arr(1)) }, next())
    const eighth = childRef(ROOT_REF, { index: 7 })
    const second = childRef(ROOT_REF, { index: 1 })
    openContainer(state, eighth, { kind: 'array', len: 1 })
    openContainer(state, second, { kind: 'array', len: 1 })

    applyArrayWindow(state, root, 0, { len: 4, entries: [] }, next())
    expect(root.len).toBe(4)
    expect([...root.entries.keys()].sort()).toEqual([0, 1, 2, 3])
    expect(state.containers.has(eighth.key)).toBe(false)
    expect(state.containers.has(second.key)).toBe(true)
  })
})

describe('明细缓存', () => {
  const sum = (entries: Iterable<JsonEntry>) => [...entries].reduce((total, entry) => total + entryCost(entry), 0)

  it('字节数随写入、替换、数组变短增减，与逐格重算一致', () => {
    const { state, root } = rootArray(10)
    applyArrayWindow(state, root, 0, { len: 10, entries: Array.from({ length: 10 }, (_, i) => str('x'.repeat(i))) }, next())
    expect(root.cacheBytes).toBe(sum(root.entries.values()))
    setEntry(state, ROOT_KEY, 3, str('y'.repeat(1000)), next())
    expect(root.cacheBytes).toBe(sum(root.entries.values()))
    applyArrayWindow(state, root, 0, { len: 4, entries: [] }, next())
    expect(root.entries.size).toBe(4)
    expect(root.cacheBytes).toBe(sum(root.entries.values()))
  })

  it('数组：超过条数上限时丢离中心最远的，当前节点那一格与有容器的子节点留着', () => {
    const { state, root } = rootArray(1000)
    applyArrayWindow(state, root, 0, { len: 1000, entries: Array.from({ length: 1000 }, (_, i) => (i === 5 ? arr(2) : str('v'))) }, next())
    openContainer(state, childRef(ROOT_REF, { index: 5 }), { kind: 'array', len: 2 })
    trimCache(state, root, 900, 3, { entries: 200, bytes: Infinity })
    expect(root.entries.size).toBeLessThanOrEqual(150)
    expect(root.entries.has(3)).toBe(true)
    expect(root.entries.has(5)).toBe(true)
    expect(root.entries.has(900)).toBe(true)
    expect(root.entries.has(500)).toBe(false)
    expect(root.cacheBytes).toBe(sum(root.entries.values()))
  })

  it('修剪不会让展开的子树从布局里消失、行号漂移（10 万项数组展开第 5 项，再滚到很远）', () => {
    const { state, root } = rootArray(100_000)
    applyArrayWindow(state, root, 0, { len: 100_000, entries: Array.from({ length: 100 }, (_, i) => (i === 5 ? arr(5) : str('v'))) }, next())
    openContainer(state, childRef(ROOT_REF, { index: 5 }), { kind: 'array', len: 5 })
    const before = buildLayout(state).count
    expect(before).toBe(1 + 100_000 + 5)
    for (let start = 100; start < 30_000; start += 100) {
      applyArrayWindow(state, root, start, { len: 100_000, entries: Array.from({ length: 100 }, () => str('v')) }, next())
    }
    expect(root.entries.size).toBeLessThan(30_000)
    expect(entryOf(state, childRef(ROOT_REF, { index: 5 }))).toEqual(arr(5))
    expect(buildLayout(state).count).toBe(before)
  })

  it('对象：按字节上限丢离中心最远的；被筛掉的名字最先丢；有容器的、当前节点的留着', () => {
    const names = Array.from({ length: 1000 }, (_, i) => `k${i}`)
    const { state, root } = rootObject(names)
    const big = 'z'.repeat(2048)
    applyObjectWindow(state, root, names.map(text), names.map((name) => (name === 'k3' ? obj(1) : str(big))), next())
    openContainer(state, nameRef(ROOT_REF, 'k3'), { kind: 'object', len: 1 })
    const limit = 200 * entryCost(str(big))
    trimCache(state, root, 800, nameId(text('k10')), { entries: Infinity, bytes: limit })
    expect(root.cacheBytes).toBeLessThanOrEqual(limit * 0.75)
    expect(root.cacheBytes).toBe(sum(root.entries.values()))
    for (const kept of ['k3', 'k10', 'k800', 'k760', 'k840']) expect(root.entries.has(kept)).toBe(true)
    expect(root.entries.has('k100')).toBe(false)

    // 筛选之后，不在显示里的名字比离中心远的显示中的名字先丢
    root.filter = 'k8'
    applyFilter(root)
    applyObjectWindow(state, root, names.map(text), names.map((name) => (name === 'k3' ? obj(1) : str(big))), next())
    trimCache(state, root, 0, null, { entries: Infinity, bytes: limit })
    expect(root.entries.has('k8')).toBe(true)
    expect(root.entries.has('k899')).toBe(true)
    expect(root.entries.has('k500')).toBe(false)
  })

  it('没超上限时不修剪', () => {
    const { state, root } = rootArray(10)
    applyArrayWindow(state, root, 0, { len: 10, entries: Array.from({ length: 10 }, () => str('v')) }, next())
    trimCache(state, root, 0, null, { entries: 10, bytes: Infinity })
    expect(root.entries.size).toBe(10)
  })
})

describe('openContainer', () => {
  it('折叠再展开沿用原来的状态；上次取名单失败的回到待取；变了种类的重建', () => {
    const { state, root } = rootObject(['a'])
    applyObjectWindow(state, root, [text('a')], [obj(2)], next())
    const a = nameRef(ROOT_REF, 'a')
    const first = openContainer(state, a, { kind: 'object', len: 2 }) as ObjectContainer
    applyObjectKeys(first, { status: 'listed', len: 2, names: [text('x'), text('y')] })
    state.expanded.delete(a.key)
    expect(openContainer(state, a, { kind: 'object', len: 2 })).toBe(first)
    expect(first.listing.status).toBe('listed')

    first.listing = { status: 'error', message: 'x' }
    openContainer(state, a, { kind: 'object', len: 2 })
    expect(first.listing.status).toBe('loading')

    const rebuilt = openContainer(state, a, { kind: 'array', len: 4 })
    expect(rebuilt).not.toBe(first)
    expect(rebuilt.kind).toBe('array')
  })
})

describe('planFetches', () => {
  it('数组按对齐的块取，视口先排、预取后排，在途的块不重发', () => {
    const { state } = rootArray(1050)
    const layout = buildLayout(state)
    const tracker = new FetchTracker()

    // 行号 = 下标 + 1（根占第 0 行）
    let plans = planFetches(layout, [[150, 260], [1, 50]], tracker)
    expect(plans.map((plan) => (plan.kind === 'array' ? [plan.start, plan.count] : null))).toEqual([
      [100, ARRAY_BLOCK],
      [200, ARRAY_BLOCK],
      [0, ARRAY_BLOCK],
    ])

    tracker.add(ROOT_KEY, fetchItems(plans[0]))
    plans = planFetches(layout, [[150, 260]], tracker)
    expect(plans.map((plan) => (plan.kind === 'array' ? plan.block : null))).toEqual([2])

    // 最后一块不满
    plans = planFetches(layout, [[1040, 2000]], tracker)
    expect(plans.map((plan) => (plan.kind === 'array' ? [plan.start, plan.count] : null))).toEqual([[1000, 50]])
  })

  it('已经取到的不再取；区间越界被夹住', () => {
    const { state, root } = rootArray(250)
    applyArrayWindow(state, root, 0, { len: 250, entries: Array.from({ length: 100 }, () => str('v')) }, next())
    const plans = planFetches(buildLayout(state), [[-50, 500]], new FetchTracker())
    expect(plans.map((plan) => (plan.kind === 'array' ? plan.block : null))).toEqual([1, 2])
  })

  it('对象按名字取，每批不超过窗口上限，跳过筛选行与已取到的', () => {
    const names = Array.from({ length: 1200 }, (_, index) => `k${index}`)
    const { state, root } = rootObject(names)
    applyObjectWindow(state, root, [text('k0')], [str('v')], next())
    const plans = planFetches(buildLayout(state), [[0, 5000]], new FetchTracker())
    expect(plans.map((plan) => (plan.kind === 'object' ? plan.names.length : 0))).toEqual([
      OBJECT_WINDOW_LIMIT,
      OBJECT_WINDOW_LIMIT,
      1199 - 2 * OBJECT_WINDOW_LIMIT,
    ])
    const first = plans[0]
    expect(first.kind === 'object' && first.names[0]).toEqual(text('k1'))
  })

  it('窗口读取失败过的容器不再自动取，等重试', () => {
    const { state, root } = rootArray(10)
    root.windowError = 'boom'
    expect(planFetches(buildLayout(state), [[0, 100]], new FetchTracker())).toEqual([])
  })

  it('同一个名字在两个区间里只排一次', () => {
    const { state } = rootObject(['a', 'b', 'c'])
    const plans = planFetches(buildLayout(state), [[1, 2], [0, 3]], new FetchTracker())
    expect(plans).toHaveLength(1)
    expect(plans[0].kind === 'object' && plans[0].names.map((name) => name.text)).toEqual(['a', 'b', 'c'])
  })
})

describe('FetchTracker', () => {
  it('按容器登记，删光了不留空集合', () => {
    const tracker = new FetchTracker()
    tracker.add('k', [1, 2])
    expect(tracker.has('k', 1)).toBe(true)
    expect(tracker.has('other', 1)).toBe(false)
    tracker.delete('k', [1, 2])
    expect(tracker.has('k', 2)).toBe(false)
  })
})

describe('filterNames', () => {
  it('按显示文本、不分大小写地包含', () => {
    const names = [text('UserName'), text('user_id'), text('a\tb'), binary('/w==')]
    expect(filterNames(names, 'USER').map(jsonNameLabel)).toEqual(['UserName', 'user_id'])
    expect(filterNames(names, 'x09').map(jsonNameLabel)).toEqual(['a\\x09b'])
    expect(filterNames(names, '\\xff').map(jsonNameLabel)).toEqual(['\\xff'])
    expect(filterNames(names, '')).toHaveLength(4)
  })
})

describe('jsonPreview', () => {
  it('数字是服务端的字面量原文，不经过数值转换', () => {
    for (const literal of ['9223372036854775808', '1.0', '-0.0', '1e400', '0.10000000149011612']) {
      expect(jsonPreview({ kind: 'number', literal }, false)).toEqual({ tone: 'literal', text: literal })
    }
    expect(jsonPreview({ kind: 'boolean', value: false }, false)).toEqual({ tone: 'literal', text: 'false' })
    expect(jsonPreview({ kind: 'null' }, false)).toEqual({ tone: 'literal', text: 'null' })
  })

  it('字符串加引号、压成一行、截短；非 UTF-8 是十六进制、不加引号', () => {
    expect(jsonPreview({ kind: 'string', bytes: 3, value: text('a\nb') }, false)).toEqual({
      tone: 'string',
      text: '"a↵ b"',
      binary: false,
    })
    const long = 'x'.repeat(STRING_PREVIEW_CHARS + 50)
    const preview = jsonPreview({ kind: 'string', bytes: long.length, value: text(long) }, false)
    expect(preview.tone === 'string' && preview.text).toBe(`"${'x'.repeat(STRING_PREVIEW_CHARS)}…"`)
    expect(jsonPreview({ kind: 'string', bytes: 1, value: binary('/w==') }, false)).toEqual({
      tone: 'string',
      text: 'ff',
      binary: true,
    })
    expect(jsonPreview({ kind: 'string', bytes: 9_000_000, value: null }, false)).toEqual({ tone: 'omitted' })
  })

  it('很长的值先截再排版，截过的一定带省略号', () => {
    const huge = 'y'.repeat(64 * 1024)
    const preview = jsonPreview({ kind: 'string', bytes: huge.length, value: text(huge) }, false)
    expect(preview.tone === 'string' && preview.text).toBe(`"${'y'.repeat(STRING_PREVIEW_CHARS)}…"`)
    // 截下的那一段全是回车，排版后变短了：仍然要说出后面还有
    const carriage = `${'\r'.repeat(STRING_PREVIEW_CHARS * 2)}tail`
    const shrunk = jsonPreview({ kind: 'string', bytes: carriage.length, value: text(carriage) }, false)
    expect(shrunk.tone === 'string' && shrunk.text).toBe('"…"')
    const bytes = new Uint8Array(4096).fill(0xff)
    let raw = ''
    for (const byte of bytes) raw += String.fromCharCode(byte)
    const hex = jsonPreview({ kind: 'string', bytes: bytes.length, value: binary(btoa(raw)) }, false)
    expect(hex.tone === 'string' && hex.text.length).toBe(STRING_PREVIEW_CHARS + 1)
    expect(hex.tone === 'string' && hex.text.startsWith('ff ff ff')).toBe(true)
    expect(hex.tone === 'string' && hex.text.endsWith('…')).toBe(true)
  })

  it('容器：空的写 {} / []，折叠的写省略，展开后不再显示', () => {
    expect(jsonPreview({ kind: 'object', len: 0 }, false)).toEqual({ tone: 'container', text: '{}' })
    expect(jsonPreview({ kind: 'object', len: 2 }, false)).toEqual({ tone: 'container', text: '{…}' })
    expect(jsonPreview({ kind: 'array', len: 2 }, true)).toEqual({ tone: 'container', text: '' })
    expect(jsonPreview({ kind: 'array', len: 0 }, true)).toEqual({ tone: 'container', text: '[]' })
  })
})

describe('drawerValueOf', () => {
  it('没取回的字符串是「0 字节、共 N 字节」的截断值', () => {
    expect(drawerValueOf({ kind: 'string', bytes: 123, value: null })).toEqual({
      text: '',
      base64: null,
      totalBytes: 123,
    })
  })

  it('取回了的字符串原样；数字、布尔、null 给原文；容器没有', () => {
    const value = text('hello')
    expect(drawerValueOf({ kind: 'string', bytes: 5, value })).toBe(value)
    expect(drawerValueOf({ kind: 'number', literal: '-0.0' })).toEqual(text('-0.0'))
    expect(drawerValueOf({ kind: 'boolean', value: true })).toEqual(text('true'))
    expect(drawerValueOf({ kind: 'null' })).toEqual(text('null'))
    expect(drawerValueOf({ kind: 'object', len: 1 })).toBeNull()
  })
})

describe('写入之后的本地状态', () => {
  /** 根是 6 项的数组，[1] 与 [4] 展开，[4][0] 也展开 */
  function nested() {
    const { state, root } = rootArray(6)
    applyArrayWindow(state, root, 0, { len: 6, entries: [str('a'), arr(1), str('c'), str('d'), arr(2), str('f')] }, next())
    const one = childRef(ROOT_REF, { index: 1 })
    const four = childRef(ROOT_REF, { index: 4 })
    const oneC = openContainer(state, one, { kind: 'array', len: 1 }) as ArrayContainer
    const fourC = openContainer(state, four, { kind: 'array', len: 2 }) as ArrayContainer
    applyArrayWindow(state, oneC, 0, { len: 1, entries: [str('x')] }, next())
    applyArrayWindow(state, fourC, 0, { len: 2, entries: [arr(1), str('y')] }, next())
    const fourZero = childRef(four, { index: 0 })
    const fourZeroC = openContainer(state, fourZero, { kind: 'array', len: 1 }) as ArrayContainer
    applyArrayWindow(state, fourZeroC, 0, { len: 1, entries: [str('deep')] }, next())
    return { state, root, one, four, fourZero }
  }

  it('数组插入：写点之后的明细作废待取（没有并发保护，要让视口重取），展开的子树按新下标保留、待核对', () => {
    const { state, root, one, four } = nested()
    const seq = next()
    shiftArray(state, root, 3, 1, seq)

    expect(root.len).toBe(7)
    expect(root.structureSeq).toBe(seq)
    // 写点之前原样
    expect(root.entries.get(2)).toEqual(str('c'))
    expect(state.containers.has(one.key)).toBe(true)
    // 写点之后：没有子容器的作废，有子容器的那一格挪到新下标、记进 recheck
    expect([...root.entries.keys()].sort()).toEqual([0, 1, 2, 5])
    expect(root.entries.get(5)).toEqual(arr(2))
    expect([...root.recheck]).toEqual([5])
    expect(root.cacheBytes).toBe([...root.entries.values()].reduce((sum, e) => sum + entryCost(e), 0))
    // [4] 挪到 [5]，连同它展开的 [4][0]
    const five = childRef(ROOT_REF, { index: 5 })
    const fiveC = state.containers.get(five.key)
    expect(state.containers.has(four.key)).toBe(false)
    expect(fiveC?.childId).toBe(5)
    expect(fiveC?.path).toEqual([{ index: 5 }])
    expect(fiveC?.structureSeq).toBe(seq)
    const fiveZero = state.containers.get(childRef(five, { index: 0 }).key)
    expect(fiveZero?.parentKey).toBe(five.key)
    expect(fiveZero?.trail).toEqual([{ index: 5 }, { index: 0 }])
    expect(state.expanded.has(five.key)).toBe(true)
    expect(state.expanded.has(childRef(five, { index: 0 }).key)).toBe(true)

    expect(render(buildLayout(state))).toEqual([
      '$:array -',
      '  [0]:string',
      '  [1]:array -',
      '    [0]:string',
      '  [2]:string',
      '  [3]:?',
      '  [4]:?',
      '  [5]:array -',
      '    [0]:array -',
      '      [0]:string',
      '    [1]:string',
      '  [6]:?',
    ])
  })

  it('数组删除：被删的那一项连同子树丢掉；之后没有子容器的作废，有的挪回一位、待核对', () => {
    const { state, root, one, four } = nested()
    shiftArray(state, root, 1, -1, next())
    expect(root.len).toBe(5)
    expect(state.containers.has(one.key)).toBe(false)
    expect([...root.entries.keys()].sort()).toEqual([0, 3])
    expect(root.entries.get(3)).toEqual(arr(2))
    expect([...root.recheck]).toEqual([3])
    const three = childRef(ROOT_REF, { index: 3 })
    expect(state.containers.get(three.key)?.trail).toEqual([{ index: 3 }])
    expect(state.containers.has(four.key)).toBe(false)
    const threeZero = state.containers.get(childRef(three, { index: 0 }).key)
    expect(threeZero?.kind === 'array' && threeZero.entries.get(0)).toEqual(str('deep'))
    expect(render(buildLayout(state))).toEqual([
      '$:array -',
      '  [0]:string',
      '  [1]:?',
      '  [2]:?',
      '  [3]:array -',
      '    [0]:array -',
      '      [0]:string',
      '    [1]:string',
      '  [4]:?',
    ])
  })

  it('待核对的格子照样排进取数计划；取回来种类对得上就留着子树，对不上就标成过时、子树丢掉', () => {
    const { state, root } = nested()
    shiftArray(state, root, 3, 1, next())
    const layout = buildLayout(state)
    const plans = planFetches(layout, [[0, layout.count - 1]], new FetchTracker())
    expect(plans.map((plan) => (plan.kind === 'array' && plan.container === root ? plan.block : null))).toContain(0)

    const five = childRef(ROOT_REF, { index: 5 })
    applyArrayWindow(state, root, 0, { len: 7, entries: [str('a'), arr(1), str('c'), str('n'), str('d'), arr(2), str('f')] }, next())
    expect(root.recheck.size).toBe(0)
    expect(state.containers.has(five.key)).toBe(true)

    // 再插一次，这回 [6] 上取回来的是字符串：不是同一个东西了
    shiftArray(state, root, 0, 1, next())
    const six = childRef(ROOT_REF, { index: 6 })
    expect(state.containers.has(six.key)).toBe(true)
    applyArrayWindow(state, root, 0, { len: 8, entries: Array.from({ length: 8 }, () => str('z')) }, next())
    expect(entryOf(state, six)).toEqual({ state: 'stale' })
    expect(state.containers.has(six.key)).toBe(false)
  })

  it('选中落到哪个兄弟：先下一个，没有就前一个，都没有为 null', () => {
    const { state, root } = rootArray(3)
    shiftArray(state, root, 1, -1, next())
    expect(siblingAfterRemoval(root, 1)).toEqual({ index: 1 })
    shiftArray(state, root, 1, -1, next())
    expect(siblingAfterRemoval(root, 1)).toEqual({ index: 0 })
    shiftArray(state, root, 0, -1, next())
    expect(siblingAfterRemoval(root, 0)).toBeNull()

    const objectTree = rootObject(['a', 'b', 'c'])
    removeObjectField(objectTree.state, objectTree.root, text('b'), next())
    expect(siblingAfterRemoval(objectTree.root, 1)).toEqual({ name: text('c') })
    removeObjectField(objectTree.state, objectTree.root, text('c'), next())
    expect(siblingAfterRemoval(objectTree.root, 1)).toEqual({ name: text('a') })
  })

  it('宽对象头部的字段总数跟着重读的值走', () => {
    const state = createTreeState()
    setEntry(state, null, null, obj(80_000), next())
    const root = openContainer(state, ROOT_REF, { kind: 'object', len: 80_000 }) as ObjectContainer
    applyObjectKeys(root, { status: 'tooWide', len: 80_000, canForce: true })
    setEntry(state, null, null, obj(80_001), next())
    expect(root.listing).toMatchObject({ status: 'tooWide', len: 80_001, canForce: true })
  })

  it('删最后一项、往空位追加', () => {
    const { state, root } = rootArray(2)
    applyArrayWindow(state, root, 0, { len: 2, entries: [str('a'), str('b')] }, next())
    shiftArray(state, root, 1, -1, next())
    expect([root.len, [...root.entries.keys()]]).toEqual([1, [0]])
    shiftArray(state, root, 1, 1, next())
    expect([root.len, [...root.entries.keys()]]).toEqual([2, [0]])
  })

  it('长度按序号记账：本地改的长度不会被更早的窗口改回去，更晚的照样生效', () => {
    const { state, root } = rootArray(3)
    const old = next()
    shiftArray(state, root, 3, 1, next())
    applyArrayWindow(state, root, 0, { len: 3, entries: [] }, old)
    expect(root.len).toBe(4)
    applyArrayWindow(state, root, 0, { len: 9, entries: [] }, next())
    expect(root.len).toBe(9)
  })

  it('对象删字段：名单、筛选结果、按名称打开的、明细、子树都拿掉', () => {
    const names = Array.from({ length: FILTER_MIN_FIELDS }, (_, i) => `f${i}`)
    const { state, root } = rootObject(names)
    applyObjectWindow(state, root, [text('f1')], [obj(1)], next())
    openContainer(state, nameRef(ROOT_REF, 'f1'), { kind: 'object', len: 1 })
    root.filter = 'f1'
    applyFilter(root)
    const seq = next()
    removeObjectField(state, root, text('f1'), seq)
    expect(root.listing.status === 'listed' && root.listing.names.length).toBe(FILTER_MIN_FIELDS - 1)
    expect(root.filtered?.some((name) => name.text === 'f1')).toBe(false)
    expect(root.entries.has('f1')).toBe(false)
    expect(state.containers.has(nameRef(ROOT_REF, 'f1').key)).toBe(false)
    expect(root.structureSeq).toBe(seq)
    expect(root.cacheBytes).toBe(0)
  })

  it('宽对象新增字段：挂到按名称打开的字段里，不重复；删掉时也从那里拿掉', () => {
    const state = createTreeState()
    setEntry(state, null, null, obj(80_000), next())
    const root = openContainer(state, ROOT_REF, { kind: 'object', len: 80_000 }) as ObjectContainer
    applyObjectKeys(root, { status: 'tooWide', len: 80_000, canForce: false })
    openName(root, text('k'))
    openName(root, text('k'))
    expect(render(buildLayout(state))).toEqual(['$:object -', '  <wide>', '  k:?'])
    removeObjectField(state, root, text('k'), next())
    expect(render(buildLayout(state))).toEqual(['$:object -', '  <wide>'])
  })

  it('当前节点跟着挪：插入点之后的下标 +1，删掉的那一项（或它的子树）里为 null，别处不动', () => {
    const array = nameRef(ROOT_REF, 'list')
    const at = (index: number, ...rest: number[]) =>
      rest.reduce((ref, i) => childRef(ref, { index: i }), childRef(array, { index }))
    expect(shiftRef(at(5, 2), array, 3, 1)?.trail).toEqual([{ name: text('list') }, { index: 6 }, { index: 2 }])
    expect(shiftRef(at(5, 2), array, 3, 1)?.key).toBe(at(6, 2).key)
    expect(shiftRef(at(2), array, 3, 1)).toEqual(at(2))
    expect(shiftRef(at(3), array, 3, -1)).toBeNull()
    expect(shiftRef(at(3, 0), array, 3, -1)).toBeNull()
    expect(shiftRef(at(4), array, 3, -1)?.key).toBe(at(3).key)
    expect(shiftRef(array, array, 0, 1)).toBe(array)
    const other = nameRef(ROOT_REF, 'other')
    expect(shiftRef(other, array, 0, 1)).toBe(other)
  })

  it('refOfTrail 由显示路径重建引用', () => {
    const ref = refOfTrail([{ name: text('a') }, { index: 2 }])
    expect(ref.key).toBe(childRef(nameRef(ROOT_REF, 'a'), { index: 2 }).key)
    expect(refOfTrail([])).toBe(ROOT_REF)
  })
})
