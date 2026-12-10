import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope } from 'vue'
import { createPinia, setActivePinia } from 'pinia'
import * as redis from '@/api/redis'
import { AppFault } from '@/api/invoke'
import { childRef, refOfRow, ROOT_REF, type JsonNodeRef } from '@/lib/jsonTree'
import { textKeyId } from '@/lib/redisKey'
import { useUiStore } from '@/stores/ui'
import type { JsonEntry, JsonValue, RedisText } from '@/types/ipc'
import { useJsonTree } from './useJsonTree'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('@/api/redis', () => ({
  deleteJsonNode: vi.fn(),
  getJsonNode: vi.fn(),
  getJsonObjectKeys: vi.fn(),
  getJsonObjectWindow: vi.fn(),
  getJsonArrayWindow: vi.fn(),
  jsonDisplayPath: vi.fn(),
}))

const text = (value: string): RedisText => ({ text: value, base64: null, totalBytes: null })
const ok = (value: JsonValue): JsonEntry => ({ state: 'ok', value })
const obj = (len: number) => ok({ kind: 'object', len })
const arr = (len: number) => ok({ kind: 'array', len })
const str = (value: string) => ok({ kind: 'string', bytes: value.length, value: text(value) })
const num = (n: number) => ok({ kind: 'number', literal: String(n) })
const fault = (code: string, args?: Record<string, number>) =>
  new AppFault({ code, message: code, detail: null, recoverable: true, args })
const nameRef = (parent: JsonNodeRef, name: string) => childRef(parent, { name: text(name) })

const KEY = textKeyId('doc')

function setup() {
  const scope = effectScope()
  const onVanished = vi.fn()
  const tree = scope.run(() => useJsonTree({ sessionId: 's', keyName: KEY, onVanished }))!
  return { tree, scope, onVanished }
}

/** 推进节流计时器，并让其间的请求回来 */
const settle = () => vi.advanceTimersByTimeAsync(500)

describe('useJsonTree', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    vi.resetAllMocks()
    vi.useFakeTimers()
  })

  afterEach(() => {
    vi.useRealTimers()
  })

  it('根是对象：自动展开、取名单，再按视口按名字取明细', async () => {
    vi.mocked(redis.getJsonNode).mockResolvedValue(obj(3))
    vi.mocked(redis.getJsonObjectKeys).mockResolvedValue({
      status: 'listed',
      len: 3,
      names: [text('a'), text('b'), text('c')],
    })
    vi.mocked(redis.getJsonObjectWindow).mockResolvedValue([str('x'), arr(2), obj(0)])
    const { tree, scope } = setup()

    await tree.load()
    tree.setRange(0, 20)
    await settle()

    expect(redis.getJsonNode).toHaveBeenCalledWith('s', KEY, [])
    expect(redis.getJsonObjectKeys).toHaveBeenCalledWith('s', KEY, [], false)
    expect(redis.getJsonObjectWindow).toHaveBeenCalledTimes(1)
    expect(redis.getJsonObjectWindow).toHaveBeenCalledWith('s', KEY, [], ['YQ==', 'Yg==', 'Yw=='])
    expect(tree.status.value).toEqual({ status: 'ready' })
    expect(tree.selection.value).toBe(ROOT_REF)
    expect(tree.layout.value.count).toBe(4)
    expect(tree.entryOf(nameRef(ROOT_REF, 'b'))).toEqual(arr(2))

    // 再滚一次：都取到了，不再发
    tree.setRange(0, 20)
    await settle()
    expect(redis.getJsonObjectWindow).toHaveBeenCalledTimes(1)
    scope.stop()
  })

  it('key 已不在或已不是 JSON：发 vanished，不再继续', async () => {
    vi.mocked(redis.getJsonNode).mockRejectedValue(fault('redis.json_key_changed'))
    const { tree, scope, onVanished } = setup()
    await tree.load()
    expect(onVanished).toHaveBeenCalledTimes(1)
    expect(tree.status.value.status).toBe('gone')
    scope.stop()
  })

  it('窗口里遇到 json_key_changed 同样发 vanished', async () => {
    vi.mocked(redis.getJsonNode).mockResolvedValue(arr(5))
    vi.mocked(redis.getJsonArrayWindow).mockRejectedValue(fault('redis.json_key_changed'))
    const { tree, scope, onVanished } = setup()
    await tree.load()
    tree.setRange(0, 10)
    await settle()
    expect(onVanished).toHaveBeenCalledTimes(1)
    expect(tree.status.value.status).toBe('gone')
    scope.stop()
  })

  it('其他错误：容器记下原因、头部出一行，不随滚动反复重取；重试再取', async () => {
    vi.mocked(redis.getJsonNode).mockResolvedValue(arr(5))
    vi.mocked(redis.getJsonArrayWindow).mockRejectedValueOnce(fault('redis.command_failed'))
    const { tree, scope } = setup()
    await tree.load()
    tree.setRange(0, 10)
    await settle()
    expect(redis.getJsonArrayWindow).toHaveBeenCalledTimes(1)
    expect(tree.layout.value.rowAt(1)?.kind).toBe('windowError')

    tree.setRange(0, 10)
    await settle()
    expect(redis.getJsonArrayWindow).toHaveBeenCalledTimes(1)

    vi.mocked(redis.getJsonArrayWindow).mockResolvedValue({ len: 5, entries: [str('a'), str('b'), str('c'), str('d'), str('e')] })
    const root = tree.containerOf('')
    if (!root) throw new Error('root container missing')
    tree.retryWindow(root)
    await settle()
    expect(redis.getJsonArrayWindow).toHaveBeenCalledTimes(2)
    expect(redis.getJsonArrayWindow).toHaveBeenLastCalledWith('s', KEY, [], 0, 5)
    expect(tree.layout.value.rowAt(1)?.kind).toBe('node')
    scope.stop()
  })

  it('数组长度以最新窗口为准', async () => {
    vi.mocked(redis.getJsonNode).mockResolvedValue(arr(300))
    vi.mocked(redis.getJsonArrayWindow).mockImplementation(async (_s, _k, _p, start, count) => ({
      len: 150,
      entries: Array.from({ length: Math.max(0, Math.min(count, 150 - start)) }, () => str('v')),
    }))
    const { tree, scope } = setup()
    await tree.load()
    expect(tree.layout.value.count).toBe(301)
    tree.setRange(0, 40)
    await settle()
    expect(tree.layout.value.count).toBe(151)
    scope.stop()
  })

  it('展开时路径已不在：这一行标成已不在，不弹通知', async () => {
    vi.mocked(redis.getJsonNode).mockResolvedValue(obj(1))
    vi.mocked(redis.getJsonObjectKeys)
      .mockResolvedValueOnce({ status: 'listed', len: 1, names: [text('a')] })
      .mockRejectedValueOnce(fault('redis.json_path_missing'))
    vi.mocked(redis.getJsonObjectWindow).mockResolvedValue([obj(4)])
    const { tree, scope } = setup()
    const notifyError = vi.spyOn(useUiStore(), 'notifyError')
    await tree.load()
    tree.setRange(0, 5)
    await settle()

    const a = nameRef(ROOT_REF, 'a')
    tree.expand(a)
    await settle()
    expect(redis.getJsonObjectKeys).toHaveBeenLastCalledWith('s', KEY, [{ name: 'YQ==' }], false)
    expect(tree.entryOf(a)).toEqual({ state: 'missing' })
    expect(tree.containerOf(a.key)).toBeUndefined()
    expect(notifyError).not.toHaveBeenCalled()
    scope.stop()
  })

  it('宽对象：不列名单；「仍然列出」带 force 再取一次', async () => {
    vi.mocked(redis.getJsonNode).mockResolvedValue(obj(80_000))
    vi.mocked(redis.getJsonObjectKeys)
      .mockResolvedValueOnce({ status: 'tooWide', len: 80_000, canForce: true })
      .mockResolvedValueOnce({ status: 'listed', len: 2, names: [text('x'), text('y')] })
    vi.mocked(redis.getJsonObjectWindow).mockResolvedValue([str('1'), str('2')])
    const { tree, scope } = setup()
    await tree.load()
    tree.setRange(0, 10)
    await settle()
    expect(tree.layout.value.rowAt(1)?.kind).toBe('wide')
    // 没有名单时不按位置取任何明细
    expect(redis.getJsonObjectWindow).not.toHaveBeenCalled()

    const root = tree.containerOf('')
    if (root?.kind !== 'object') throw new Error('root container missing')
    tree.forceList(root)
    tree.forceList(root)
    await settle()
    expect(redis.getJsonObjectKeys).toHaveBeenCalledTimes(2)
    expect(redis.getJsonObjectKeys).toHaveBeenLastCalledWith('s', KEY, [], true)
    expect(tree.layout.value.count).toBe(3)
    scope.stop()
  })

  it('名单字节超限：只剩按名称打开；打开的字段挂上来并选中', async () => {
    vi.mocked(redis.getJsonNode).mockResolvedValue(obj(10))
    vi.mocked(redis.getJsonObjectKeys).mockRejectedValue(fault('redis.json_keys_too_large', { limitMib: 8 }))
    vi.mocked(redis.getJsonObjectWindow).mockResolvedValueOnce([str('v')]).mockResolvedValueOnce([{ state: 'missing' }])
    const { tree, scope } = setup()
    const ui = useUiStore()
    const prompt = vi.spyOn(ui, 'prompt')
    const notify = vi.spyOn(ui, 'notify').mockImplementation(() => {})
    await tree.load()
    await settle()
    const root = tree.containerOf('')
    if (root?.kind !== 'object') throw new Error('root container missing')
    expect(root.listing.status).toBe('tooLarge')
    expect(tree.layout.value.rowAt(1)?.kind).toBe('wide')

    prompt.mockResolvedValueOnce({ name: 'k' })
    const tick = tree.revealTick.value
    await tree.openByName(root)
    expect(redis.getJsonObjectWindow).toHaveBeenCalledWith('s', KEY, [], ['aw=='])
    expect(tree.layout.value.count).toBe(3)
    expect(tree.selection.value?.key).toBe(nameRef(ROOT_REF, 'k').key)
    expect(tree.revealTick.value).toBe(tick + 1)

    prompt.mockResolvedValueOnce({ name: 'nope' })
    await tree.openByName(root)
    expect(notify).toHaveBeenCalledWith('warn', expect.stringContaining('nope'))
    expect(tree.layout.value.count).toBe(3)
    scope.stop()
  })

  it('刷新节点：子树按新值重建；当前节点所在的容器没了就退到最近的祖先', async () => {
    vi.mocked(redis.getJsonNode).mockResolvedValueOnce(obj(1)).mockResolvedValueOnce(str('flat now'))
    vi.mocked(redis.getJsonObjectKeys)
      .mockResolvedValueOnce({ status: 'listed', len: 1, names: [text('a')] })
      .mockResolvedValueOnce({ status: 'listed', len: 1, names: [text('b')] })
    vi.mocked(redis.getJsonObjectWindow).mockResolvedValueOnce([obj(1)]).mockResolvedValue([str('leaf')])
    const { tree, scope } = setup()
    await tree.load()
    tree.setRange(0, 10)
    await settle()
    const a = nameRef(ROOT_REF, 'a')
    tree.expand(a)
    await settle()
    const b = nameRef(a, 'b')
    const row = tree.layout.value.rowAt(tree.layout.value.indexOf(b))
    expect(row?.kind === 'node' && refOfRow(row).key).toBe(b.key)
    tree.select(b)

    await tree.refreshNode(a)
    expect(redis.getJsonNode).toHaveBeenLastCalledWith('s', KEY, [{ name: 'YQ==' }])
    expect(tree.entryOf(a)).toEqual(str('flat now'))
    expect(tree.selection.value?.key).toBe(a.key)
    expect(tree.layout.value.count).toBe(2)
    scope.stop()
  })

  it('折叠时当前节点在子树里：移到被折叠的节点上', async () => {
    vi.mocked(redis.getJsonNode).mockResolvedValue(arr(2))
    vi.mocked(redis.getJsonArrayWindow).mockResolvedValue({ len: 2, entries: [str('a'), str('b')] })
    const { tree, scope } = setup()
    await tree.load()
    tree.select(childRef(ROOT_REF, { index: 1 }))
    tree.collapse(ROOT_REF)
    expect(tree.selection.value).toBe(ROOT_REF)
    scope.stop()
  })

  it('名单请求在途时刷新节点：新容器照样取名单，不会永远停在读取中', async () => {
    vi.mocked(redis.getJsonNode).mockResolvedValue(obj(2))
    let resolveFirst: (value: Awaited<ReturnType<typeof redis.getJsonObjectKeys>>) => void = () => {}
    vi.mocked(redis.getJsonObjectKeys)
      .mockImplementationOnce(() => new Promise((resolve) => (resolveFirst = resolve)))
      .mockResolvedValue({ status: 'listed', len: 2, names: [text('a'), text('b')] })
    vi.mocked(redis.getJsonObjectWindow).mockResolvedValue([num(1), num(2)])
    const { tree, scope } = setup()
    await tree.load()
    await tree.refreshNode(ROOT_REF)
    resolveFirst({ status: 'listed', len: 2, names: [text('stale')] })
    await settle()
    const root = tree.containerOf('')
    expect(root?.kind === 'object' && root.listing.status).toBe('listed')
    expect(redis.getJsonObjectKeys).toHaveBeenCalledTimes(2)
    expect(tree.layout.value.count).toBe(3)
    scope.stop()
  })

  it('节点变了种类、再变回对象后展开：旧的名单请求还在途也照样取', async () => {
    vi.mocked(redis.getJsonNode).mockResolvedValueOnce(obj(1))
    vi.mocked(redis.getJsonObjectKeys).mockResolvedValueOnce({ status: 'listed', len: 1, names: [text('a')] })
    vi.mocked(redis.getJsonObjectWindow).mockResolvedValue([obj(3)])
    const { tree, scope } = setup()
    await tree.load()
    tree.setRange(0, 5)
    await settle()

    const a = nameRef(ROOT_REF, 'a')
    let resolveStuck: (value: Awaited<ReturnType<typeof redis.getJsonObjectKeys>>) => void = () => {}
    vi.mocked(redis.getJsonObjectKeys)
      .mockImplementationOnce(() => new Promise((resolve) => (resolveStuck = resolve)))
      .mockResolvedValueOnce({ status: 'listed', len: 3, names: [text('x'), text('y'), text('z')] })
    tree.expand(a)
    // 名单还没回来，这个节点先变成字符串（容器被丢掉），又变回对象
    vi.mocked(redis.getJsonNode).mockResolvedValueOnce(str('flat')).mockResolvedValueOnce(obj(3))
    await tree.refreshNode(a)
    expect(tree.containerOf(a.key)).toBeUndefined()
    await tree.refreshNode(a)
    tree.expand(a)
    await settle()
    const container = tree.containerOf(a.key)
    expect(container?.kind === 'object' && container.listing.status).toBe('listed')
    resolveStuck({ status: 'listed', len: 1, names: [text('old')] })
    await settle()
    const after = tree.containerOf(a.key)
    expect(after?.kind === 'object' && after.listing.status === 'listed' && after.listing.names.map((n) => n.text)).toEqual([
      'x',
      'y',
      'z',
    ])
    scope.stop()
  })

  it('数组变短、选中的子节点越界：选中退到数组本身，更深的选中也一样', async () => {
    vi.mocked(redis.getJsonNode).mockResolvedValue(arr(300))
    vi.mocked(redis.getJsonArrayWindow).mockImplementation(async (_s, _k, path, start, count) =>
      path.length
        ? { len: 5, entries: Array.from({ length: count }, (_, i) => num(start + i)) }
        : { len: 300, entries: Array.from({ length: count }, (_, i) => (start + i === 250 ? arr(5) : num(start + i))) },
    )
    const { tree, scope } = setup()
    await tree.load()
    tree.setRange(240, 260)
    await settle()
    const item = childRef(ROOT_REF, { index: 250 })
    tree.expand(item)
    await settle()
    tree.select(childRef(item, { index: 3 }))

    vi.mocked(redis.getJsonArrayWindow).mockImplementation(async (_s, _k, _p, start, count) => ({
      len: 10,
      entries: Array.from({ length: Math.max(0, Math.min(count, 10 - start)) }, (_, i) => num(start + i)),
    }))
    const root = tree.containerOf('')
    if (root?.kind !== 'array') throw new Error('root container missing')
    tree.retryWindow(root)
    tree.setRange(0, 20)
    // 让一窗数组明细回来：把前一块的明细作废，逼它重取
    root.entries.delete(0)
    await settle()
    expect(root.len).toBe(10)
    expect(tree.selection.value?.key).toBe(ROOT_REF.key)
    expect(tree.entryOf(tree.selection.value!)).toEqual(arr(300))

    // 直接子节点越界
    tree.select(childRef(ROOT_REF, { index: 7 }))
    vi.mocked(redis.getJsonArrayWindow).mockResolvedValue({ len: 5, entries: [num(0), num(1), num(2), num(3), num(4)] })
    root.entries.delete(0)
    tree.setRange(0, 20)
    await settle()
    expect(tree.selection.value?.key).toBe(ROOT_REF.key)
    scope.stop()
  })

  it('滚过很远、缓存被修剪之后，展开的子节点那一格还在，行数不变', async () => {
    vi.mocked(redis.getJsonNode).mockImplementation(async (_s, _k, path) => (path.length ? arr(5) : arr(100_000)))
    vi.mocked(redis.getJsonArrayWindow).mockImplementation(async (_s, _k, path, start, count) => ({
      len: path.length ? 5 : 100_000,
      entries: Array.from({ length: count }, (_, i) => (path.length === 0 && start + i === 5 ? arr(5) : num(start + i))),
    }))
    const { tree, scope } = setup()
    await tree.load()
    tree.setRange(0, 20)
    await settle()
    const fifth = childRef(ROOT_REF, { index: 5 })
    tree.expand(fifth)
    await settle()
    const before = tree.layout.value.count
    for (let row = 100; row <= 50_000; row += 500) {
      tree.setRange(row, row + 30)
      await settle()
    }
    const root = tree.containerOf('')
    expect(root?.entries.size).toBeLessThan(30_000)
    expect(tree.entryOf(fifth)).toEqual(arr(5))
    expect(tree.layout.value.count).toBe(before)
    scope.stop()
  })

  it('按名称打开的对话框开着时树重新读取了：回答作废，不发请求也不报错', async () => {
    vi.mocked(redis.getJsonNode).mockResolvedValue(obj(80_000))
    vi.mocked(redis.getJsonObjectKeys).mockResolvedValue({ status: 'tooWide', len: 80_000, canForce: false })
    const { tree, scope } = setup()
    const ui = useUiStore()
    let answer: (value: Record<string, string> | null) => void = () => {}
    vi.spyOn(ui, 'prompt').mockImplementation(() => new Promise((resolve) => (answer = resolve)))
    const notify = vi.spyOn(ui, 'notify').mockImplementation(() => {})
    await tree.load()
    await settle()
    const root = tree.containerOf('')
    if (root?.kind !== 'object') throw new Error('root container missing')
    const pending = tree.openByName(root)
    await tree.load()
    answer({ name: 'k' })
    await pending
    expect(redis.getJsonObjectWindow).not.toHaveBeenCalled()
    expect(notify).not.toHaveBeenCalled()
    scope.stop()
  })

  it('重新读取后，上一棵树在途的请求回来也不落到新树上', async () => {
    let resolveOld: (value: JsonEntry) => void = () => {}
    vi.mocked(redis.getJsonNode)
      .mockReturnValueOnce(new Promise((resolve) => (resolveOld = resolve)))
      .mockResolvedValueOnce(str('new'))
    const { tree, scope } = setup()
    const first = tree.load()
    await tree.load()
    resolveOld(obj(9))
    await first
    expect(tree.entryOf(ROOT_REF)).toEqual(str('new'))
    scope.stop()
  })
})

describe('useJsonTree：写入之后', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    vi.resetAllMocks()
    vi.useFakeTimers()
  })

  afterEach(() => {
    vi.useRealTimers()
  })

  /** 根是 6 项的数组，[4] 是展开着的数组 */
  async function arrayTree() {
    vi.mocked(redis.getJsonNode).mockResolvedValue(arr(6))
    vi.mocked(redis.getJsonArrayWindow).mockImplementation(async (_s, _k, path, start, count) =>
      path.length
        ? { len: 2, entries: [num(40), num(41)] }
        : { len: 6, entries: Array.from({ length: count }, (_, i) => (start + i === 4 ? arr(2) : num(start + i))) },
    )
    const setupResult = setup()
    await setupResult.tree.load()
    setupResult.tree.setRange(0, 20)
    await settle()
    setupResult.tree.expand(childRef(ROOT_REF, { index: 4 }))
    await settle()
    return setupResult
  }

  it('修改值：只重读这个节点，别处的展开不动', async () => {
    const { tree, scope } = await arrayTree()
    vi.mocked(redis.getJsonNode).mockResolvedValueOnce(str('changed'))
    const target = childRef(ROOT_REF, { index: 1 })
    await tree.afterWrite({ kind: 'edit', ref: target })
    expect(redis.getJsonNode).toHaveBeenLastCalledWith('s', KEY, [{ index: 1 }])
    expect(tree.entryOf(target)).toEqual(str('changed'))
    expect(tree.containerOf(childRef(ROOT_REF, { index: 4 }).key)).toBeDefined()
    scope.stop()
  })

  it('插入：插入点之后展开的子树挪一位还展开着，数组重读长度，新元素被选中', async () => {
    const { tree, scope } = await arrayTree()
    vi.mocked(redis.getJsonNode).mockResolvedValueOnce(arr(7))
    await tree.afterWrite({ kind: 'insert', array: ROOT_REF, index: 2 })
    expect(tree.containerOf(childRef(ROOT_REF, { index: 4 }).key)).toBeUndefined()
    const moved = tree.containerOf(childRef(ROOT_REF, { index: 5 }).key)
    expect(moved?.kind === 'array' && moved.len).toBe(2)
    expect(tree.selection.value?.key).toBe(childRef(ROOT_REF, { index: 2 }).key)
    const root = tree.containerOf('')
    expect(root?.kind === 'array' && root.len).toBe(7)
    // 1 根 + 7 项 + [5] 展开的 2 项
    expect(tree.layout.value.count).toBe(10)
    scope.stop()
  })

  it('插入之前发出的窗口回来时整窗丢弃，按新的下标重取', async () => {
    vi.mocked(redis.getJsonNode).mockResolvedValue(arr(3))
    let finish: (value: Awaited<ReturnType<typeof redis.getJsonArrayWindow>>) => void = () => {}
    vi.mocked(redis.getJsonArrayWindow)
      .mockImplementationOnce(() => new Promise((resolve) => (finish = resolve)))
      .mockResolvedValue({ len: 4, entries: [num(0), num(99), num(1), num(2)] })
    const { tree, scope } = setup()
    await tree.load()
    tree.setRange(0, 10)
    await vi.advanceTimersByTimeAsync(100)
    vi.mocked(redis.getJsonNode).mockResolvedValueOnce(arr(4))
    await tree.afterWrite({ kind: 'insert', array: ROOT_REF, index: 1 })
    // 旧窗口带着旧下标回来：[1] 那一格不能是插入之前的 1
    finish({ len: 3, entries: [num(0), num(1), num(2)] })
    await settle()
    expect(tree.entryOf(childRef(ROOT_REF, { index: 1 }))).toEqual(num(99))
    expect(tree.entryOf(childRef(ROOT_REF, { index: 3 }))).toEqual(num(2))
    scope.stop()
  })

  it('新增字段：重取名单（「仍然列出」的照样带 force），选中新字段', async () => {
    vi.mocked(redis.getJsonNode).mockResolvedValue(obj(80_000))
    vi.mocked(redis.getJsonObjectKeys)
      .mockResolvedValueOnce({ status: 'tooWide', len: 80_000, canForce: true })
      .mockResolvedValueOnce({ status: 'listed', len: 2, names: [text('a'), text('b')] })
      .mockResolvedValueOnce({ status: 'listed', len: 3, names: [text('a'), text('b'), text('new')] })
    vi.mocked(redis.getJsonObjectWindow).mockResolvedValue([num(1), num(2), num(3)])
    const { tree, scope } = setup()
    await tree.load()
    await settle()
    const root = tree.containerOf('')
    if (root?.kind !== 'object') throw new Error('root container missing')
    tree.forceList(root)
    await settle()
    vi.mocked(redis.getJsonNode).mockResolvedValueOnce(obj(80_001))
    await tree.afterWrite({ kind: 'addField', container: ROOT_REF, name: text('new') })
    expect(redis.getJsonObjectKeys).toHaveBeenLastCalledWith('s', KEY, [], true)
    expect(tree.selection.value?.key).toBe(nameRef(ROOT_REF, 'new').key)
    expect(tree.layout.value.indexOf(tree.selection.value!)).toBe(3)
    scope.stop()
  })

  it('删除数组元素：之后的挪回一位，选中跟着挪；选中被删的就落到下一个兄弟', async () => {
    const { tree, scope } = await arrayTree()
    tree.select(childRef(childRef(ROOT_REF, { index: 4 }), { index: 1 }))
    vi.mocked(redis.deleteJsonNode).mockResolvedValueOnce(undefined)
    vi.mocked(redis.getJsonNode).mockResolvedValueOnce(arr(5))
    expect(await tree.removeNode(childRef(ROOT_REF, { index: 2 }))).toBe(true)
    expect(redis.deleteJsonNode).toHaveBeenCalledWith('s', KEY, [{ index: 2 }])
    expect(tree.selection.value?.key).toBe(childRef(childRef(ROOT_REF, { index: 3 }), { index: 1 }).key)
    expect(tree.containerOf(childRef(ROOT_REF, { index: 3 }).key)).toBeDefined()
    expect(redis.getJsonNode).toHaveBeenLastCalledWith('s', KEY, [])

    tree.select(childRef(ROOT_REF, { index: 3 }))
    vi.mocked(redis.deleteJsonNode).mockResolvedValueOnce(undefined)
    vi.mocked(redis.getJsonNode).mockResolvedValueOnce(arr(4))
    await tree.removeNode(childRef(ROOT_REF, { index: 3 }))
    expect(tree.selection.value?.key).toBe(childRef(ROOT_REF, { index: 3 }).key)
    expect(tree.isRemoveGuarded(tree.selection.value!)).toBe(false)
    scope.stop()
  })

  it('删除对象字段：从名单里拿掉；选中落到兄弟，没有兄弟才退到父节点，并且挡住键盘 Delete 连着删父节点', async () => {
    vi.mocked(redis.getJsonNode).mockResolvedValue(obj(2))
    vi.mocked(redis.getJsonObjectKeys).mockResolvedValue({ status: 'listed', len: 2, names: [text('a'), text('b')] })
    vi.mocked(redis.getJsonObjectWindow).mockResolvedValue([num(1), num(2)])
    const { tree, scope } = setup()
    await tree.load()
    tree.setRange(0, 5)
    await settle()
    tree.select(nameRef(ROOT_REF, 'a'))
    vi.mocked(redis.deleteJsonNode).mockResolvedValueOnce(undefined)
    vi.mocked(redis.getJsonNode).mockResolvedValueOnce(obj(1))
    await tree.removeNode(nameRef(ROOT_REF, 'a'))
    expect(tree.selection.value?.key).toBe(nameRef(ROOT_REF, 'b').key)
    expect(tree.layout.value.count).toBe(2)

    vi.mocked(redis.deleteJsonNode).mockResolvedValueOnce(undefined)
    vi.mocked(redis.getJsonNode).mockResolvedValueOnce(obj(0))
    await tree.removeNode(nameRef(ROOT_REF, 'b'))
    expect(tree.selection.value?.key).toBe(ROOT_REF.key)
    expect(tree.isRemoveGuarded(ROOT_REF)).toBe(true)
    // 用户自己挪一次选中就解除
    tree.select(ROOT_REF)
    expect(tree.isRemoveGuarded(ROOT_REF)).toBe(false)
    scope.stop()
  })

  it('删除失败的分流：key 没了直接 vanished；目标已不在说明并刷新父节点；其余照写', async () => {
    const { tree, scope, onVanished } = await arrayTree()
    const ui = useUiStore()
    const notify = vi.spyOn(ui, 'notify').mockImplementation(() => {})
    const notifyError = vi.spyOn(ui, 'notifyError').mockImplementation(() => fault('x'))

    vi.mocked(redis.deleteJsonNode).mockRejectedValueOnce(fault('redis.json_path_missing'))
    vi.mocked(redis.getJsonNode).mockResolvedValueOnce(arr(5))
    expect(await tree.removeNode(childRef(ROOT_REF, { index: 1 }))).toBe(false)
    expect(notify).toHaveBeenCalledWith('warn', expect.any(String), null)
    await settle()
    expect(redis.getJsonNode).toHaveBeenLastCalledWith('s', KEY, [])

    vi.mocked(redis.deleteJsonNode).mockRejectedValueOnce(fault('redis.json_not_written'))
    await tree.removeNode(childRef(ROOT_REF, { index: 1 }))
    expect(notifyError).toHaveBeenCalledTimes(1)

    vi.mocked(redis.deleteJsonNode).mockRejectedValueOnce(fault('redis.json_key_changed'))
    await tree.removeNode(childRef(ROOT_REF, { index: 1 }))
    expect(onVanished).toHaveBeenCalledTimes(1)
    expect(tree.status.value.status).toBe('gone')
    scope.stop()
  })

  it('根不能删', async () => {
    const { tree, scope } = await arrayTree()
    expect(await tree.removeNode(ROOT_REF)).toBe(false)
    expect(redis.deleteJsonNode).not.toHaveBeenCalled()
    scope.stop()
  })
})

describe('useJsonTree：写入的并发与防误删', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    vi.resetAllMocks()
    vi.useFakeTimers()
  })

  afterEach(() => {
    vi.useRealTimers()
  })

  async function arrayOf(len: number, valueAt: (index: number) => JsonEntry = (index) => num(index)) {
    vi.mocked(redis.getJsonNode).mockResolvedValue(arr(len))
    vi.mocked(redis.getJsonArrayWindow).mockImplementation(async (_s, _k, _p, start, count) => ({
      len,
      entries: Array.from({ length: Math.max(0, Math.min(count, len - start)) }, (_, i) => valueAt(start + i)),
    }))
    const result = setup()
    await result.tree.load()
    result.tree.setRange(0, 30)
    await settle()
    return result
  }

  it('删除同时只跑一个：在途时新的删除直接忽略', async () => {
    const { tree, scope } = await arrayOf(5)
    let finish: () => void = () => {}
    vi.mocked(redis.deleteJsonNode).mockReturnValueOnce(new Promise<void>((resolve) => (finish = resolve)))
    const first = tree.removeNode(childRef(ROOT_REF, { index: 1 }))
    expect(tree.removing.value).toBe(true)
    expect(await tree.removeNode(childRef(ROOT_REF, { index: 1 }))).toBe(false)
    finish()
    expect(await first).toBe(true)
    expect(redis.deleteJsonNode).toHaveBeenCalledTimes(1)
    expect(tree.removing.value).toBe(false)
    scope.stop()
  })

  it('结果不明的失败（超时、command_failed）：照写，并重读父节点', async () => {
    const { tree, scope } = await arrayOf(5)
    const notifyError = vi.spyOn(useUiStore(), 'notifyError').mockImplementation(() => fault('x'))
    vi.mocked(redis.getJsonNode).mockClear()
    vi.mocked(redis.deleteJsonNode).mockRejectedValueOnce(fault('redis.command_failed'))
    expect(await tree.removeNode(childRef(ROOT_REF, { index: 2 }))).toBe(false)
    expect(notifyError).toHaveBeenCalledTimes(1)
    expect(redis.getJsonNode).toHaveBeenCalledWith('s', KEY, [])
    scope.stop()
  })

  it('按下标删除之后，写点之后的行按服务端此刻的内容重取，不是把旧缓存挪一位', async () => {
    // 别的客户端先从头部删了一项：服务端的 [5] 其实是屏幕上的 [6]
    const { tree, scope } = await arrayOf(8, (index) => str(`v${index}`))
    vi.mocked(redis.deleteJsonNode).mockResolvedValueOnce(undefined)
    vi.mocked(redis.getJsonNode).mockResolvedValueOnce(arr(6))
    vi.mocked(redis.getJsonArrayWindow).mockImplementation(async () => ({
      len: 6,
      entries: ['v1', 'v2', 'v3', 'v4', 'v5', 'v7'].map(str),
    }))
    await tree.removeNode(childRef(ROOT_REF, { index: 5 }))
    // 本地刚删完：写点之前原样，之后的待取
    expect(tree.entryOf(childRef(ROOT_REF, { index: 4 }))).toEqual(str('v4'))
    expect(tree.entryOf(childRef(ROOT_REF, { index: 5 }))).toBeUndefined()
    await settle()
    // 重取之后如实显示：服务端删掉的是原来的 v6，屏幕上的 v5 还在
    expect(tree.entryOf(childRef(ROOT_REF, { index: 4 }))).toEqual(str('v5'))
    expect(tree.entryOf(childRef(ROOT_REF, { index: 5 }))).toEqual(str('v7'))
    scope.stop()
  })

  it('发出之后数组被挪过位：单个节点的重读回来丢掉，不落到别的项上', async () => {
    const { tree, scope } = await arrayOf(5)
    let finish: (value: JsonEntry) => void = () => {}
    vi.mocked(redis.getJsonNode).mockReturnValueOnce(new Promise((resolve) => (finish = resolve)))
    const pending = tree.refreshEntry(childRef(ROOT_REF, { index: 3 }))
    vi.mocked(redis.getJsonNode).mockResolvedValueOnce(arr(6))
    await tree.afterWrite({ kind: 'insert', array: ROOT_REF, index: 0 })
    finish(str('stale result for old [3]'))
    await pending
    expect(tree.entryOf(childRef(ROOT_REF, { index: 3 }))).not.toEqual(str('stale result for old [3]'))
    scope.stop()
  })

  it('名单在途时删了字段：回来的旧名单丢掉、再取一次', async () => {
    vi.mocked(redis.getJsonNode).mockResolvedValue(obj(2))
    let finish: (value: Awaited<ReturnType<typeof redis.getJsonObjectKeys>>) => void = () => {}
    vi.mocked(redis.getJsonObjectKeys)
      .mockReturnValueOnce(new Promise((resolve) => (finish = resolve)))
      .mockResolvedValueOnce({ status: 'listed', len: 1, names: [text('b')] })
    vi.mocked(redis.getJsonObjectWindow).mockResolvedValue([num(1)])
    const { tree, scope } = setup()
    await tree.load()
    vi.mocked(redis.deleteJsonNode).mockResolvedValueOnce(undefined)
    vi.mocked(redis.getJsonNode).mockResolvedValueOnce(obj(1))
    await tree.removeNode(nameRef(ROOT_REF, 'a'))
    finish({ status: 'listed', len: 2, names: [text('a'), text('b')] })
    await settle()
    expect(redis.getJsonObjectKeys).toHaveBeenCalledTimes(2)
    const root = tree.containerOf('')
    expect(root?.kind === 'object' && root.listing.status === 'listed' && root.listing.names.map((n) => n.text)).toEqual(['b'])
    scope.stop()
  })
})

describe('useJsonTree：新增字段之后选中不落在看不见的地方', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    vi.resetAllMocks()
    vi.useFakeTimers()
  })

  afterEach(() => {
    vi.useRealTimers()
  })

  it('被本地筛选挡住：清掉筛选', async () => {
    const names = Array.from({ length: 120 }, (_, i) => text(`foo${i}`))
    vi.mocked(redis.getJsonNode).mockResolvedValue(obj(120))
    vi.mocked(redis.getJsonObjectKeys)
      .mockResolvedValueOnce({ status: 'listed', len: 120, names })
      .mockResolvedValueOnce({ status: 'listed', len: 121, names: [...names, text('bar')] })
    vi.mocked(redis.getJsonObjectWindow).mockResolvedValue([])
    const { tree, scope } = setup()
    await tree.load()
    await settle()
    const root = tree.containerOf('')
    if (root?.kind !== 'object') throw new Error('root container missing')
    tree.setFilter(root, 'foo1')
    await settle()
    vi.mocked(redis.getJsonNode).mockResolvedValueOnce(obj(121))
    await tree.afterWrite({ kind: 'addField', container: ROOT_REF, name: text('bar') })
    expect(root.filter).toBe('')
    expect(tree.selection.value?.key).toBe(nameRef(ROOT_REF, 'bar').key)
    expect(tree.layout.value.indexOf(tree.selection.value!)).toBeGreaterThan(0)
    scope.stop()
  })

  it('新增之后正好超过门槛、名单变成 tooWide：挂到按名称打开的字段里', async () => {
    vi.mocked(redis.getJsonNode).mockResolvedValue(obj(1))
    vi.mocked(redis.getJsonObjectKeys)
      .mockResolvedValueOnce({ status: 'listed', len: 1, names: [text('a')] })
      .mockResolvedValueOnce({ status: 'tooWide', len: 50_001, canForce: true })
    vi.mocked(redis.getJsonObjectWindow).mockResolvedValue([num(1)])
    const { tree, scope } = setup()
    await tree.load()
    await settle()
    vi.mocked(redis.getJsonNode).mockResolvedValueOnce(obj(50_001))
    await tree.afterWrite({ kind: 'addField', container: ROOT_REF, name: text('new') })
    expect(tree.layout.value.indexOf(tree.selection.value!)).toBeGreaterThan(0)
    expect(tree.selection.value?.key).toBe(nameRef(ROOT_REF, 'new').key)
    const root = tree.containerOf('')
    expect(root?.kind === 'object' && root.listing).toMatchObject({ status: 'tooWide', len: 50_001 })
    scope.stop()
  })

  it('名单读取失败：选中对象本身，并说明', async () => {
    vi.mocked(redis.getJsonNode).mockResolvedValue(obj(1))
    vi.mocked(redis.getJsonObjectKeys).mockRejectedValue(fault('redis.command_failed'))
    const { tree, scope } = setup()
    const notify = vi.spyOn(useUiStore(), 'notify').mockImplementation(() => {})
    await tree.load()
    await settle()
    vi.mocked(redis.getJsonNode).mockResolvedValueOnce(obj(2))
    await tree.afterWrite({ kind: 'addField', container: ROOT_REF, name: text('new') })
    expect(tree.selection.value?.key).toBe(ROOT_REF.key)
    expect(notify).toHaveBeenCalledWith('info', expect.stringContaining('new'))
    scope.stop()
  })
})
