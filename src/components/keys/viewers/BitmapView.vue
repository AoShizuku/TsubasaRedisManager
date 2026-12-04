<script setup lang="ts">
import { isBinaryKey, keyLabel, type KeyId } from '@/lib/redisKey'
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue'
import { useVirtualizer } from '@tanstack/vue-virtual'
import Btn from '@/components/ui/Btn.vue'
import Icon from '@/components/ui/Icon.vue'
import Seg from '@/components/ui/Seg.vue'
import { bitcount, bitpos, getStringRange, setBit, startBitcount } from '@/api/redis'
import { toFault, type AppFault } from '@/api/invoke'
import {
  BITMAP_ROW_HEIGHT,
  SINGLE_BITCOUNT_BYTES,
  WINDOW_BYTES,
  bitInWindow,
  bitOfByte,
  defaultBytesPerRow,
  extensionOf,
  findInWindow,
  hexByte,
  isSingleWindow,
  locate,
  parseOffset,
  popcount,
  windowCount,
  windowOfOffset,
  withBit,
  type Bit,
  type BytesPerRow,
  type Extension,
} from '@/lib/bitmap'
import { formatBytes, formatCount } from '@/lib/format'
import { bytesOf } from '@/lib/redisText'
import { useTasksStore } from '@/stores/tasks'
import { useUiStore } from '@/stores/ui'

/**
 * StringViewer 的位图模式：把值的**服务端原始字节**铺成位网格，看位、找位、改位。
 *
 * 读按窗口（`WINDOW_BYTES`）、写按位（`SETBIT`），与截断契约无关：超长值、非 UTF-8 的值
 * 在这里都能看也能改。单击只选中，翻转走按钮或 Space；网格只画值里存在的位，
 * 扩展只能从跳转框显式发起。见 doc/frontend/bitmap-mode.md。
 */
const props = defineProps<{ sessionId: string; keyName: KeyId; readonly: boolean }>()
/** 命令回显与确认框里的 key 名：显示文本，不是身份 */
const keyText = computed(() => keyLabel(props.keyName))
const emit = defineEmits<{
  /** 写成功了：KeyTab 转正、刷新元信息，但不重挂 —— 窗口与选中位是用户正在看的东西 */
  changedInPlace: []
  /** 值的总长，StringViewer 的工具条显示它 */
  length: [bytes: number]
}>()

const ui = useUiStore()
const tasks = useTasksStore()

/* ── 窗口 ─────────────────────────────────────────────── */

const strlen = ref(0)
const win = ref(0)
/** 当前窗口的字节。shallowRef：改一位靠换引用（`withBit`），不需要深代理 */
const bytes = shallowRef<Uint8Array>(new Uint8Array(0))
const loaded = ref(false)
const loading = ref(false)
const fault = ref<AppFault | null>(null)

const winStart = computed(() => win.value * WINDOW_BYTES)
const winEnd = computed(() => winStart.value + bytes.value.length)
const windows = computed(() => windowCount(strlen.value))
const single = computed(() => isSingleWindow(strlen.value))
const ones = computed(() => popcount(bytes.value))

watch(strlen, (value) => emit('length', value))

let disposed = false

/**
 * 读第 `index` 个窗口。值被别处写短、窗口已不存在时退到最后一个窗口。
 * 读失败（类型被换掉是 `WRONGTYPE`）如实显示，不吞成空值。
 */
async function loadWindow(index: number): Promise<boolean> {
  loading.value = true
  try {
    const range = await getStringRange(props.sessionId, props.keyName, index * WINDOW_BYTES, WINDOW_BYTES)
    if (disposed) return false
    const count = windowCount(range.strlen)
    if (index > 0 && index >= count) return await loadWindow(count - 1)
    strlen.value = range.strlen
    win.value = index
    bytes.value = bytesOf(range.data)
    fault.value = null
    return true
  } catch (error) {
    if (!disposed) fault.value = toFault(error)
    return false
  } finally {
    loading.value = false
    loaded.value = true
  }
}

/* ── 每行宽度与虚拟化 ─────────────────────────────────── */

const perRow = ref<BytesPerRow>(4)
const perRowModel = computed({
  get: () => String(perRow.value),
  set: (value: string) => {
    perRow.value = value === '8' ? 8 : 4
  },
})
const perRowOptions = [
  { value: '4', label: '4 B', title: '格子带 0 / 1 数字，适合逐位看小值' },
  { value: '8', label: '8 B', title: '只画色块，适合看分布与「整体偏了一格」' },
]

const scroller = ref<HTMLElement | null>(null)
const rowCount = computed(() => Math.ceil(bytes.value.length / perRow.value))

const virtualizer = useVirtualizer(
  computed(() => ({
    count: rowCount.value,
    getScrollElement: () => scroller.value,
    estimateSize: () => BITMAP_ROW_HEIGHT[perRow.value],
    overscan: 8,
  })),
)

watch([perRow, rowCount], () =>
  nextTick(() => {
    virtualizer.value.measure()
    scrollToCursor()
  }),
)

interface CellView {
  offset: number
  on: boolean
}
interface ByteView {
  index: number
  hex: string
  cells: CellView[]
}
interface RowView {
  key: number
  top: number
  bitOffset: number
  byteOffset: number
  bytes: ByteView[]
}

const rows = computed<RowView[]>(() => {
  const data = bytes.value
  const start = winStart.value
  return virtualizer.value.getVirtualItems().map((item) => {
    const first = start + item.index * perRow.value
    const views: ByteView[] = []
    for (let k = 0; k < perRow.value; k += 1) {
      const index = first + k
      const local = index - start
      if (local >= data.length) break
      const byte = data[local]
      const cells: CellView[] = []
      for (let bit = 0; bit < 8; bit += 1) {
        cells.push({ offset: index * 8 + bit, on: bitOfByte(byte, bit) === 1 })
      }
      views.push({ index, hex: hexByte(byte), cells })
    }
    return { key: item.index, top: item.start, bitOffset: first * 8, byteOffset: first, bytes: views }
  })
})

const totalHeight = computed(() => virtualizer.value.getTotalSize())

/* ── 选中与移动 ───────────────────────────────────────── */

/** 选中的 bit offset（整个值里的），null = 没有可选的位 */
const cursor = ref<number | null>(null)
const cursorByte = computed(() => (cursor.value === null ? null : locate(cursor.value).byte))

function scrollToCursor() {
  if (cursor.value === null) return
  const local = locate(cursor.value).byte - winStart.value
  if (local < 0 || local >= bytes.value.length) return
  virtualizer.value.scrollToIndex(Math.floor(local / perRow.value), { align: 'auto' })
}

interface Note {
  /** 发了什么命令（等宽显示） */
  cmd?: string
  text: string
  error?: boolean
  /** 查找到了扫描上限：从这里接着找 */
  resume?: { bit: Bit; fromByte: number }
}

/** 底部状态行：上一个动作做了什么。命令原样写出，用户看得到每次点击发了什么 */
const note = ref<Note>({ text: '' })

/** 跳过去；不在当前窗口就先换窗。返回是否落到了那一位 */
async function moveTo(offset: number, next?: Note): Promise<boolean> {
  pending.value = null
  const target = windowOfOffset(offset)
  if (target !== win.value || !loaded.value) {
    if (!(await loadWindow(target))) return false
  }
  if (offset >= strlen.value * 8) return false
  cursor.value = offset
  if (next) note.value = next
  await nextTick()
  scrollToCursor()
  return true
}

function onGridClick(event: MouseEvent) {
  const cell = (event.target as HTMLElement).closest<HTMLElement>('[data-o]')
  if (!cell) return
  pending.value = null
  cursor.value = Number(cell.dataset.o)
  scroller.value?.focus({ preventScroll: true })
}

function onKeydown(event: KeyboardEvent) {
  const step: Record<string, number> = {
    ArrowLeft: -1,
    ArrowRight: 1,
    ArrowUp: -perRow.value * 8,
    ArrowDown: perRow.value * 8,
  }
  if (event.key in step) {
    event.preventDefault()
    if (cursor.value === null) return
    const offset = cursor.value + step[event.key]
    if (offset >= 0 && offset < strlen.value * 8) void moveTo(offset)
  } else if (event.key === ' ') {
    event.preventDefault()
    void flip()
  }
}

/* ── 悬停提示 ─────────────────────────────────────────── */

const root = ref<HTMLElement | null>(null)
const hover = ref<{ offset: number; x: number; y: number } | null>(null)

function onGridOver(event: MouseEvent) {
  const cell = (event.target as HTMLElement).closest<HTMLElement>('[data-o]')
  const host = root.value
  if (!cell || !host) {
    hover.value = null
    return
  }
  const box = cell.getBoundingClientRect()
  const base = host.getBoundingClientRect()
  hover.value = {
    offset: Number(cell.dataset.o),
    x: box.left - base.left + box.width / 2,
    y: box.top - base.top,
  }
}

const hoverInfo = computed(() => {
  if (!hover.value) return null
  const { offset } = hover.value
  const where = locate(offset)
  return { offset, byte: where.byte, index: where.index, value: bitInWindow(bytes.value, winStart.value, offset) }
})

/* ── 选中位详情 ───────────────────────────────────────── */

const detail = computed(() => {
  if (cursor.value === null) return null
  const where = locate(cursor.value)
  const local = where.byte - winStart.value
  if (local < 0 || local >= bytes.value.length) return null
  const byte = bytes.value[local]
  return {
    offset: cursor.value,
    ...where,
    byteValue: byte,
    value: bitOfByte(byte, where.index),
    cells: Array.from({ length: 8 }, (_, index) => bitOfByte(byte, index)),
  }
})

const READONLY_TITLE = '只读会话：可查看与查找，不可写入'

/* ── 写：翻转与撤销 ───────────────────────────────────── */

const busy = ref(false)

/**
 * `SETBIT` 并核对原值。原值与网格上的不一致，说明别人改过这一位：重读当前窗口，
 * 而不是只改一格 —— 那一格对了，周围可能也已经不是屏幕上的样子。
 */
async function writeBit(offset: number, value: Bit, shown: Bit): Promise<Bit> {
  const old = await setBit(props.sessionId, props.keyName, offset, value)
  fullCount.value = null
  const cmd = `SETBIT ${keyText.value} ${offset} ${value}`
  if (old !== shown) {
    await loadWindow(win.value)
    note.value = { cmd, text: `→ 原值 ${old}，与显示的不一致：这一位被别处改过，已重读当前窗口`, error: true }
  } else {
    bytes.value = withBit(bytes.value, winStart.value, offset, value)
    note.value = { cmd, text: `→ 原值 ${old}` }
  }
  emit('changedInPlace')
  return old
}

async function flip() {
  const current = detail.value
  if (props.readonly || busy.value || !current) return
  const next = (current.value ^ 1) as Bit
  busy.value = true
  try {
    const old = await writeBit(current.offset, next, current.value)
    ui.notify('ok', '已写入', `SETBIT ${keyText.value} ${current.offset} ${next}`, {
      label: '撤销',
      run: () => void undo(current.offset, old, next),
    })
  } catch (error) {
    ui.notifyError(error, '写入失败')
  } finally {
    busy.value = false
  }
}

/** 撤销就是反向 `SETBIT`。它刻意不再带「撤销」：撤销的撤销就是再点一次翻转 */
async function undo(offset: number, old: Bit, written: Bit) {
  try {
    await writeBit(offset, old, written)
    ui.notify('ok', '已撤销', `SETBIT ${keyText.value} ${offset} ${old}`)
  } catch (error) {
    ui.notifyError(error, '撤销失败')
  }
}

/* ── 跳转与扩展 ───────────────────────────────────────── */

const jumpText = ref('')
/** 跳转框输入了值之外的 offset，等用户决定要不要扩展 */
const pending = ref<Extension | null>(null)

function onJump() {
  const parsed = parseOffset(jumpText.value)
  if (!parsed.ok) {
    pending.value = null
    note.value = { text: parsed.reason, error: true }
    return
  }
  const extension = extensionOf(parsed.offset, strlen.value)
  if (extension) {
    pending.value = extension
    return
  }
  const where = locate(parsed.offset)
  void moveTo(parsed.offset, {
    text: `已跳到 offset ${formatCount(parsed.offset)}（字节 ${formatCount(where.byte)}）`,
  })
}

/**
 * 扩展并置为 1。这是误点永远到不了的路径：网格只画存在的位，只有跳转框能走到这里。
 * 补零超过 1 MiB 走危险确认 —— `SETBIT` 一次分配、执行期间阻塞服务端。
 * 扩展不能撤销（反向 `SETBIT` 只清位，值不会变短），所以这次的通知不带「撤销」。
 */
async function extend() {
  const extension = pending.value
  if (!extension || props.readonly || busy.value) return
  if (extension.needsConfirm) {
    const ok = await ui.confirm({
      title: `把值扩展到 ${formatBytes(extension.newLength)}？`,
      body:
        `offset ${formatCount(extension.offset)} 在当前值（${formatBytes(strlen.value)}）之外。` +
        `SETBIT 会把值补零扩展到 ${formatBytes(extension.newLength)}：服务端一次分配这么多内存，` +
        '执行期间阻塞其他命令。扩展之后撤销只能清掉这一位，不能把值缩回去。',
      // 与删除确认同一个写法：二进制 key 的转义写法后面注明「二进制」
      detail: isBinaryKey(props.keyName) ? `${keyText.value}（二进制）` : keyText.value,
      confirmText: '扩展并写入',
      danger: true,
    })
    if (!ok) return
  }
  busy.value = true
  const before = strlen.value
  const cmd = `SETBIT ${keyText.value} ${extension.offset} 1`
  try {
    await setBit(props.sessionId, props.keyName, extension.offset, 1)
    fullCount.value = null
    emit('changedInPlace')
    // 值变长了：即使落点还在当前窗口也要重读，否则窗口里没有新补的字节、strlen 也是旧的
    await loadWindow(windowOfOffset(extension.offset))
    await moveTo(extension.offset)
    note.value = {
      cmd,
      text: `→ 值从 ${formatBytes(before)} 扩展到 ${formatBytes(strlen.value)}`,
    }
    ui.notify('ok', `已扩展到 ${formatBytes(strlen.value)}，扩展不能撤销`, cmd)
  } catch (error) {
    ui.notifyError(error, '写入失败')
  } finally {
    busy.value = false
  }
}

function cancelExtend() {
  pending.value = null
  note.value = { text: '已取消' }
}

/* ── 查找下一个 0 / 1 ─────────────────────────────────── */

/** 当前窗口里选中位之后的部分在本地查，命中就不发命令；查不到再从窗口末尾交给后端 */
async function find(bit: Bit) {
  if (busy.value) return
  pending.value = null
  const from = cursor.value === null ? winStart.value * 8 : cursor.value + 1
  const local = findInWindow(bytes.value, winStart.value, from, bit)
  if (local !== null) {
    await moveTo(local, { text: `下一个 ${bit} 在当前窗口内，本地命中，未发命令` })
    return
  }
  await scanFrom(bit, winEnd.value)
}

async function scanFrom(bit: Bit, fromByte: number) {
  if (fromByte >= strlen.value) {
    note.value = { text: `已到值的末尾，之后没有 ${bit}` }
    return
  }
  busy.value = true
  note.value = { text: `正在从字节 ${formatCount(fromByte)} 起查找…` }
  try {
    const result = await bitpos(props.sessionId, props.keyName, bit, fromByte)
    if (disposed) return
    strlen.value = result.strlen
    if (result.position !== null) {
      const where = locate(result.position)
      await moveTo(result.position, {
        cmd: 'BITPOS',
        text: `→ 下一个 ${bit} 在 offset ${formatCount(result.position)}（字节 ${formatCount(where.byte)}）`,
      })
    } else if (result.scannedToByte < result.strlen) {
      note.value = {
        cmd: 'BITPOS',
        text: `→ 之后 16 MiB 内没有 ${bit}（查到字节 ${formatCount(result.scannedToByte - 1)}）`,
        resume: { bit, fromByte: result.scannedToByte },
      }
    } else {
      note.value = { cmd: 'BITPOS', text: `→ 之后没有 ${bit}` }
    }
  } catch (error) {
    note.value = { text: toFault(error).text, error: true }
  } finally {
    busy.value = false
  }
}

/* ── 窗口翻页 ─────────────────────────────────────────── */

async function goWindow(delta: number) {
  const target = win.value + delta
  if (target < 0 || target >= windows.value) return
  pending.value = null
  if (!(await loadWindow(target))) return
  cursor.value = bytes.value.length ? winStart.value * 8 : null
  if (scroller.value) scroller.value.scrollTop = 0
  note.value = { cmd: `GETRANGE ${keyText.value} ${winStart.value} ${winEnd.value - 1}`, text: '' }
}

/* ── 全量计数 ─────────────────────────────────────────── */

/** 写过之后清空：结果已经不对应现在的值，留着就是说谎 */
const fullCount = ref<{ ones: number; chunked: boolean; incomplete: boolean } | null>(null)
/** 'single' = 一条 BITCOUNT 在途；其他字符串 = 任务 id */
const counting = ref<string | null>(null)

const countProgress = computed(() => {
  const id = counting.value
  if (!id || id === 'single') return null
  const summary = tasks.tasks.get(id)
  return summary ? { done: summary.processed, total: summary.total } : null
})

/**
 * 不超过 1 MiB 一条 `BITCOUNT`；更大的走任务 `bitcount`，1 MiB 一块、可取消。
 * 分块不是原子的，结果旁标「分块计数」。
 */
async function countAll() {
  if (counting.value) return
  if (strlen.value <= SINGLE_BITCOUNT_BYTES) {
    counting.value = 'single'
    try {
      const total = await bitcount(props.sessionId, props.keyName)
      if (disposed) return
      fullCount.value = { ones: total, chunked: false, incomplete: false }
      note.value = { cmd: `BITCOUNT ${keyText.value}`, text: `→ ${formatCount(total)}` }
    } catch (error) {
      note.value = { text: toFault(error).text, error: true }
    } finally {
      counting.value = null
    }
    return
  }
  try {
    const { taskId } = await startBitcount(props.sessionId, props.keyName)
    counting.value = taskId
    const unsubscribe = tasks.subscribe(taskId, (items, event) => {
      for (const item of items) {
        if (item.type === 'bitCount') {
          fullCount.value = { ones: item.ones, chunked: true, incomplete: event.failed > 0 }
        }
      }
    })
    const summary = await tasks.watchSettled(taskId)
    unsubscribe()
    if (disposed) return
    if (summary.status === 'cancelled') {
      note.value = { text: '已取消全量计数' }
    } else if (summary.status === 'failed') {
      note.value = { text: `全量计数失败：${summary.message ?? ''}`, error: true }
    } else if (summary.failed > 0) {
      note.value = { text: `分块计数完成，${summary.failed} 块失败，结果不完整：${summary.message ?? ''}`, error: true }
    } else {
      note.value = { text: `分块计数完成：${formatCount(summary.processed)} 块，每块 1 MiB` }
    }
  } catch (error) {
    note.value = { text: toFault(error).text, error: true }
  } finally {
    counting.value = null
  }
}

function cancelCount() {
  const id = counting.value
  if (id && id !== 'single') void tasks.cancel(id)
}

/* ── 生命周期 ─────────────────────────────────────────── */

onMounted(async () => {
  if (!(await loadWindow(0))) return
  perRow.value = defaultBytesPerRow(strlen.value)
  cursor.value = strlen.value > 0 ? 0 : null
  if (strlen.value > 0 && single.value) {
    note.value = { text: `值只有 ${formatBytes(strlen.value)}，整个值就是一个窗口` }
  }
})

onBeforeUnmount(() => {
  disposed = true
  // 离开位图模式就不要了：结果没人看，任务也别在后台占着连接
  cancelCount()
})
</script>

<template>
  <div class="toolbar">
    <div class="input-wrap bm-jump">
      <input
        v-model="jumpText"
        class="input mono"
        placeholder="跳到 bit offset，回车"
        @keydown.enter="onJump"
      />
    </div>
    <Btn size="sm" :disabled="busy || !loaded" title="从选中位之后找" @click="find(1)">下一个 1</Btn>
    <Btn size="sm" :disabled="busy || !loaded" title="从选中位之后找" @click="find(0)">下一个 0</Btn>
    <span class="vsep" />
    <span class="bm-label">每行</span>
    <Seg v-model="perRowModel" :options="perRowOptions" />
    <span class="spacer" />

    <template v-if="single">
      <span class="bm-win">共 {{ formatCount(strlen) }} B · {{ formatCount(strlen * 8) }} bit</span>
      <span class="vsep" />
      <span class="bm-count">
        1 的个数 <b>{{ formatCount(ones) }}</b> / {{ formatCount(bytes.length * 8) }}
      </span>
    </template>
    <template v-else>
      <Btn
        variant="ghost"
        size="sm"
        icon="chevron-left"
        icon-only
        title="上一个窗口"
        :disabled="win === 0 || loading"
        @click="goWindow(-1)"
      />
      <span class="bm-win">
        窗口 {{ formatCount(win + 1) }} / {{ formatCount(windows) }} · 字节
        {{ formatCount(winStart) }}–{{ formatCount(Math.max(winStart, winEnd - 1)) }}
      </span>
      <Btn
        variant="ghost"
        size="sm"
        icon="chevron-right"
        icon-only
        title="下一个窗口"
        :disabled="win >= windows - 1 || loading"
        @click="goWindow(1)"
      />
      <span class="vsep" />
      <span class="bm-count">
        本窗口 <b>{{ formatCount(ones) }}</b> / {{ formatCount(bytes.length * 8) }}
        <template v-if="fullCount">
          · 全量 <b>{{ formatCount(fullCount.ones) }}</b>
          <template v-if="fullCount.incomplete">（计数不完整）</template>
          <template v-else-if="fullCount.chunked">（分块计数）</template>
        </template>
      </span>
      <template v-if="!fullCount">
        <template v-if="countProgress">
          <span class="bm-count">
            正在分块计数 {{ formatCount(countProgress.done) }}
            <template v-if="countProgress.total !== null"> / {{ formatCount(countProgress.total) }}</template> 块
          </span>
          <Btn size="sm" @click="cancelCount">取消</Btn>
        </template>
        <Btn
          v-else
          size="sm"
          :disabled="counting !== null"
          :title="strlen > SINGLE_BITCOUNT_BYTES
            ? '按 1 MiB 分块对整个值计数，可取消'
            : '对整个值执行 BITCOUNT，O(N)'"
          @click="countAll"
        >
          全量计数
        </Btn>
      </template>
    </template>
  </div>

  <div ref="root" class="bm" :class="{ 'bm-loading': loading }" :data-per="perRow">
    <div v-if="fault" class="emptyline">
      <Icon name="alert-circle" :size="16" />
      <span>{{ fault.text }}</span>
      <Btn size="sm" icon="refresh" style="margin-top: 10px" @click="loadWindow(win)">重试</Btn>
    </div>
    <div v-else-if="!loaded" class="emptyline">
      <Icon name="loader" :size="16" />
      <span>正在读取…</span>
    </div>
    <div v-else-if="strlen === 0" class="emptyline">
      <Icon name="info" :size="16" />
      <span>值是空的，没有可显示的位。</span>
    </div>

    <template v-else>
      <div class="bm-head">
        <span class="bm-off">bit</span>
        <span class="bm-boff">字节</span>
        <div class="bm-bits">
          <div v-for="k in perRow" :key="k" class="bm-byte">+{{ k - 1 }}</div>
        </div>
        <div class="bm-hex">hex</div>
      </div>

      <div
        ref="scroller"
        class="bm-scroll"
        tabindex="0"
        @keydown="onKeydown"
        @click="onGridClick"
        @mouseover="onGridOver"
        @mouseleave="hover = null"
      >
        <div class="bm-rows" :style="{ height: `${totalHeight}px` }">
          <div v-for="row in rows" :key="row.key" class="bm-row" :style="{ top: `${row.top}px` }">
            <span class="bm-off">{{ formatCount(row.bitOffset) }}</span>
            <span class="bm-boff">{{ formatCount(row.byteOffset) }}</span>
            <div class="bm-bits">
              <div v-for="byte in row.bytes" :key="byte.index" class="bm-byte">
                <i
                  v-for="cell in byte.cells"
                  :key="cell.offset"
                  class="bm-c"
                  :class="{ on: cell.on, cur: cell.offset === cursor }"
                  :data-o="cell.offset"
                  >{{ perRow === 4 ? (cell.on ? 1 : 0) : '' }}</i
                >
              </div>
            </div>
            <div class="bm-hex">
              <span v-for="byte in row.bytes" :key="byte.index" :class="{ cur: byte.index === cursorByte }">
                {{ byte.hex }}
              </span>
            </div>
          </div>
        </div>
      </div>

      <div v-if="detail" class="bm-detail">
        <div>
          <div class="bd-cap">offset</div>
          <div class="bd-off">{{ formatCount(detail.offset) }}</div>
        </div>
        <div class="bd-meta">
          字节 <b>{{ formatCount(detail.byte) }}</b> · 下标 <b>{{ detail.index }}</b> · 掩码
          <span class="mono">0x{{ hexByte(detail.mask) }}</span>
          <br />
          当前值 <b>{{ detail.value }}</b>
          <span class="bd-dim">
            · 等价于 <span class="mono">GETBIT {{ keyText }} {{ detail.offset }}</span>
          </span>
        </div>
        <div class="bd-strip">
          <div class="bd-cells">
            <i
              v-for="(bit, index) in detail.cells"
              :key="index"
              class="bm-c"
              :class="{ on: bit === 1, cur: index === detail.index }"
              >{{ bit }}</i
            >
            <span class="hx">0x{{ hexByte(detail.byteValue) }}</span>
          </div>
          <div class="bd-marks">
            <span v-for="index in 8" :key="index" :class="{ cur: index - 1 === detail.index }">
              {{ index - 1 }}
            </span>
          </div>
        </div>
        <span class="spacer" />
        <Btn :disabled="readonly || busy" :title="readonly ? READONLY_TITLE : undefined" @click="flip">
          置为 {{ detail.value ? 0 : 1 }}<span class="kbd">Space</span>
        </Btn>
      </div>
    </template>

    <div v-if="hover && hoverInfo" class="bm-tip" :style="{ left: `${hover.x}px`, top: `${hover.y}px` }">
      offset <span class="mono">{{ formatCount(hoverInfo.offset) }}</span> · 字节
      <span class="mono">{{ formatCount(hoverInfo.byte) }}</span> · 下标
      <span class="mono">{{ hoverInfo.index }}</span>
      <template v-if="hoverInfo.value !== null"> · 值 <b>{{ hoverInfo.value }}</b></template>
    </div>

    <div class="bm-foot">
      <template v-if="pending">
        <span class="bm-note">
          当前 {{ formatBytes(strlen) }}（最大 offset
          {{ strlen > 0 ? formatCount(strlen * 8 - 1) : '—' }}）。offset {{ formatCount(pending.offset) }}
          在值之外，写入会补零扩展到 <b>{{ formatBytes(pending.newLength) }}</b>
        </span>
        <Btn
          size="sm"
          :variant="pending.needsConfirm ? 'danger' : 'default'"
          :disabled="readonly || busy"
          :title="readonly ? READONLY_TITLE : undefined"
          @click="extend"
        >
          扩展并置为 1{{ pending.needsConfirm ? '…' : '' }}
        </Btn>
        <Btn variant="ghost" size="sm" @click="cancelExtend">取消</Btn>
      </template>
      <span v-else class="bm-note" :class="{ 'bm-err': note.error }">
        <span v-if="note.cmd" class="mono">{{ note.cmd }}</span>
        {{ note.text }}
        <button
          v-if="note.resume"
          class="bm-link"
          :disabled="busy"
          @click="scanFrom(note.resume.bit, note.resume.fromByte)"
        >
          继续查找
        </button>
      </span>
      <span class="spacer" />
      <template v-if="readonly">
        <span class="tag">只读会话：可查看，不可写入</span>
        <span class="vsep" />
      </template>
      <span>单击选中 · 方向键移动 · Space 翻转</span>
      <span class="vsep" />
      <span>每窗口 <span class="mono">GETRANGE</span> {{ formatCount(WINDOW_BYTES) }} B</span>
    </div>
  </div>
</template>
