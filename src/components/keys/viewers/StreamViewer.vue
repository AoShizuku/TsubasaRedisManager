<script setup lang="ts">
import { keyIdBase64, type KeyId } from '@/lib/redisKey'
import { computed, onMounted, ref, shallowRef } from 'vue'
import Btn from '@/components/ui/Btn.vue'
import Icon from '@/components/ui/Icon.vue'
import VirtualTable, { type Column } from '@/components/ui/VirtualTable.vue'
import ValueDrawer from './ValueDrawer.vue'
import ValuePreview from './ValuePreview.vue'
import StreamAddDialog from '@/components/dialogs/StreamAddDialog.vue'
import StreamDeleteDialog from '@/components/dialogs/StreamDeleteDialog.vue'
import StreamTrimDialog from '@/components/dialogs/StreamTrimDialog.vue'
import StreamGroupsPanel from './StreamGroupsPanel.vue'
import { toFault } from '@/api/invoke'
import { deleteStreamEntries, deleteStreamEntriesByPolicy, getStreamEntries, getStreamGroups } from '@/api/redis'
import { capabilityBlockedReason } from '@/lib/capabilities'
import { formatBytes, formatCount } from '@/lib/format'
import { markedParts } from '@/lib/inlineMarks'
import { base64Of, bytesOf, textOf } from '@/lib/redisText'
import { STREAM_KEY_MISSING, type GroupsState } from '@/lib/streamGroups'
import {
  countOutcomes,
  entryDeleteNote,
  idsWithOutcome,
  insertStreamEntry,
  streamInsertPosition,
} from '@/lib/streamWrite'
import { useSessionsStore } from '@/stores/sessions'
import { useSettingsStore } from '@/stores/settings'
import { useUiStore } from '@/stores/ui'
import { t } from '@/i18n'
import type { RedisText, StreamDeleteOutcome, StreamEntry, StreamPage, ValueRef } from '@/types/ipc'

/**
 * Stream 视图。
 *
 * XRANGE 的区间是 ID 而不是下标或游标 —— 这正是六种类型没法共用一个取值命令
 * 的原因之一，见 doc/backend/ipc-contract.md「不做」。
 * 区间端点、XREVRANGE 的参数反序都由后端处理。
 */
const props = defineProps<{ sessionId: string; keyName: KeyId; readonly: boolean }>()
const emit = defineEmits<{
  /** 视图需要整体重挂（加载过的页作废）。XTRIM 发：裁掉的是哪一段，表里算不出来。 */
  changed: []
  /**
   * 表已经就地改好（XDEL / XDELEX / 消费组页的确认并删除移除了行、XADD 插入了行），
   * 或消费组页写成功了（确认、认领、释放、组管理……，它自己重读）：KeyTab 只需转正、刷新元信息，不重挂。
   */
  changedInPlace: []
  /** 后端说这个 Stream 已不存在（`redis.stream_key_missing`）：KeyTab 重取元信息，确认后切到失效态。 */
  vanished: []
}>()

const sessions = useSessionsStore()
const settings = useSettingsStore()
const ui = useUiStore()

const PAGE = 100

const tab = ref<'entries' | 'groups'>('entries')

/*
 * 条目表的状态。写路径就地更新时只动这几样：
 *
 * - `entries`：已加载的条目，顺序跟着 `reversed`（true = 最新在前）。
 * - `complete`：这个方向上已经读到头。最早在前时，只有读到头了，表尾才是整个 Stream 的末尾 ——
 *   XADD 的新条目一定是最新的一条，这时才能追加到表尾，否则只更新计数。
 * - `total`：后端随每一页带回的 XLEN；`null` = 还没取到过。界面上的条目总数以它为准，
 *   不是「已加载数 +」。
 */
const entries = ref<StreamEntry[]>([])
const reversed = ref(true)
const complete = ref(false)
const total = ref<number | null>(null)
const loading = ref(false)

/** 当前行（抽屉里看的那条）。与勾选是两套状态，见 doc/frontend/key-browser.md「多选」。 */
const current = ref<string | null>(null)
/** 勾中的 entry ID，只可能是已加载的行。 */
const checked = ref(new Set<string>())
const deleting = ref(false)

/**
 * 每次重读递增。续页请求回来时代数变了，说明表已经换了一批（刷新、切换排序），
 * 把旧方向的一页拼到新表上会得到一张顺序错乱的表。
 */
let epoch = 0

const selectedEntry = computed(() => entries.value.find((entry) => entry.id === current.value))

/** XDEL / XTRIM 删到 0 条，key 仍然在、类型仍是 stream —— 不能当成 key 消失了。 */
const emptyStream = computed(() => total.value === 0 && entries.value.length === 0)

const entryColumns = computed<Column[]>(() => [
  { key: 'id', label: 'ID', width: 200 },
  { key: 'fields', label: t.stream.columns.fields, grow: true },
  { key: 'count', label: t.stream.columns.fieldCount, width: 80, align: 'right' },
])

async function loadMore() {
  if (loading.value || complete.value) return
  const mine = epoch
  loading.value = true
  try {
    // 默认按时间倒序：Stream 最有价值的是最近的条目。
    // 续页从上一批的边界 ID 开排他，`(` 前缀是 Redis 的开区间语法。
    // 它要 6.2+，后端换成相邻的闭区间 ID 再发，见 values::close_exclusive_bound。
    const last = entries.value[entries.value.length - 1]?.id
    const start = last && !reversed.value ? `(${last}` : '-'
    const end = last && reversed.value ? `(${last}` : '+'

    const page = await getStreamEntries(
      props.sessionId,
      props.keyName,
      start,
      end,
      PAGE,
      reversed.value,
    )
    if (mine !== epoch) return
    entries.value.push(...page.entries)
    total.value = page.total
    complete.value = page.entries.length < PAGE
  } catch (error) {
    if (mine !== epoch) return
    ui.notifyError(error, t.stream.loadFailed)
    // 不置 complete：「加载更多」留着可以重试。置了它，最早在前时 XADD 会把新条目
    // 接到这一页后面，中间没读到的条目就成了看不见的缺口
  } finally {
    if (mine === epoch) loading.value = false
  }
}

/* ── 消费组 ───────────────────────────────────────────── */

/**
 * 消费组表的状态归这里而不归消费组页：XDEL / XTRIM 的警告要用它（见 `GroupsState`）。
 * `XINFO GROUPS` 对没有组的 Stream 回空数组，报错就是真的错了（含 NOPERM）。
 */
const groupsState = shallowRef<GroupsState>({ status: 'loading' })
let groupsSeq = 0

/**
 * 不先切回 loading：删除前的重读不该让消费组子标签闪一下。
 * 返回**这一次**读到的结论：被更新的一次读取抢先时共享状态可能还是 loading，
 * 删除前的警告必须用自己读到的，不能读共享状态。
 */
async function loadGroups(): Promise<GroupsState> {
  const mine = (groupsSeq += 1)
  let state: GroupsState
  try {
    state = { status: 'ok', groups: await getStreamGroups(props.sessionId, props.keyName) }
  } catch (error) {
    state = { status: 'error', fault: toFault(error) }
  }
  if (mine === groupsSeq) groupsState.value = state
  // key 被别处删掉了：表上的内容都已作废，交给 KeyTab 按元信息确认后切到失效态
  if (state.status === 'error' && state.fault.code === STREAM_KEY_MISSING) emit('vanished')
  return state
}

const groups = computed(() => (groupsState.value.status === 'ok' ? groupsState.value.groups : []))

/**
 * 删除类操作的消费组警告；`null` = 不用警告。XDEL / XTRIM 只删条目、不动 PEL，
 * 被删的消息若还在某个组的待确认列表里，消费者之后 XCLAIM 拿到的是空条目。
 * 读取中也是 `null`：删除入口在确认前会先重读一次，到那时已经有结论。
 */
const pendingWarning = computed(() => warningOf(groupsState.value))

function warningOf(state: GroupsState): string | null {
  if (state.status === 'error') return t.stream.pendingWarning.unknown
  if (state.status !== 'ok') return null
  const pending = state.groups.filter((group) => group.pending > 0)
  if (!pending.length) return null
  const messages = pending.reduce((sum, group) => sum + group.pending, 0)
  return t.stream.pendingWarning.dangling(pending.length, messages)
}

/** 后端单次 XDEL 的上限，见 `values::MAX_STREAM_BATCH_IDS`。勾选只来自已加载的行，到这个量级已是误操作。 */
const MAX_DELETE_IDS = 10_000

/**
 * 这些错误在发出任何 XDEL / XDELEX 之前就被拒了（能力不足要么是入口守卫拦下，要么是服务端不认这条命令），
 * 表里的内容仍然准确，不必整体重读。
 */
const REJECTED_BEFORE_DELETE = new Set([
  'redis.stream_too_many_ids',
  'redis.stream_invalid_id',
  'redis.capability_unsupported',
  'redis.readonly_write_rejected',
  'redis.connection_not_found',
])

/** 带引用策略的删除（XDELEX）要 Redis 8.2（能力 streamRefPolicy）；不可用时走 `ui.confirm` + XDEL。 */
const refPolicyBlocked = computed(() =>
  capabilityBlockedReason(sessions.sessions.get(props.sessionId)?.capabilities, 'streamRefPolicy'),
)

/* ── 重读 ─────────────────────────────────────────────── */

/** 表换了一批：旧的勾选与当前行都没有对应的行了。 */
async function reload() {
  groupsState.value = { status: 'loading' }
  await Promise.all([reloadEntries(), loadGroups()])
}

/**
 * 只重读条目，不动消费组：消费组页确认并删除中途失败时用 —— 那时消费组页自己在重读组表，
 * 把组表切回 loading 会让消费组页整个闪成「正在读取」。
 */
async function reloadEntries() {
  epoch += 1
  loading.value = false
  entries.value = []
  total.value = null
  complete.value = false
  current.value = null
  checked.value = new Set()
  await loadMore()
}

onMounted(reload)

async function toggleOrder() {
  reversed.value = !reversed.value
  await reload()
}

/** 一行放不下全部字段，先给一条压平的预览，逐个字段在下面的抽屉里看。 */
function fieldSummary(entry: StreamEntry): string {
  return entry.fields.map((f) => `${textOf(f.field)}=${textOf(f.value)}`).join('  ')
}

/* ── 抽屉：字段级选中 ─────────────────────────────────── */

/**
 * 用户在**这条** entry 上点过的字段下标。按下标记而不是按名字：字段允许重名，
 * 点了第二个 `a`，按名字找回来的是第一个。
 */
const picked = ref<{ entryId: string; index: number } | null>(null)
/**
 * 用户上一次点的字段名（原始字节的 base64）。换到别的 entry 时优先选同名字段 ——
 * 连续翻看同一种消息时，不用每条都重新点一次 `payload`。只记用户点的，
 * 中途经过一条没有这个字段的 entry 不会把偏好冲掉。
 */
const preferredField = ref<string | null>(null)

const fieldIndex = computed<number | null>(() => {
  const entry = selectedEntry.value
  if (!entry || !entry.fields.length) return null
  if (picked.value?.entryId === entry.id && picked.value.index < entry.fields.length) {
    return picked.value.index
  }
  const preferred = preferredField.value
  const same = preferred === null ? -1 : entry.fields.findIndex((f) => base64Of(f.field) === preferred)
  return same >= 0 ? same : 0
})

const selectedField = computed(() => {
  const index = fieldIndex.value
  return index === null ? null : (selectedEntry.value?.fields[index] ?? null)
})

function pickField(index: number) {
  const entry = selectedEntry.value
  const field = entry?.fields[index]
  if (!entry || !field) return
  picked.value = { entryId: entry.id, index }
  preferredField.value = base64Of(field.field)
}

/** 截断的值显示完整大小：小表里比的是「这个字段有多大」，不是「取回了多少」。 */
function fieldBytes(value: RedisText): number {
  return value.totalBytes ?? bytesOf(value).length
}

const drawerTitle = computed(() => {
  const entry = selectedEntry.value
  if (!entry) return t.stream.drawer.title
  return selectedField.value
    ? t.stream.drawer.entryField(entry.id, textOf(selectedField.value.field))
    : t.stream.drawer.entry(entry.id)
})

/**
 * 字段值按 64 KiB 截断（与 Hash 字段同一个上限），抽屉靠这个定位符重取完整值。
 * 按 entry 内下标定位，字段名只给后端校验：key 被删掉再用显式 ID 重建时，
 * 同一个 `id + index` 可能指向别的内容，对不上要报错而不是回别的字段的值。
 * 字段名走 `base64Of`：`textOf()` 对非 UTF-8 字段名给的是十六进制。
 */
const drawerTarget = computed<ValueRef | null>(() => {
  const entry = selectedEntry.value
  const index = fieldIndex.value
  const field = selectedField.value
  if (!entry || index === null || !field) return null
  return {
    kind: 'streamField',
    keyBase64: keyIdBase64(props.keyName),
    id: entry.id,
    index,
    fieldBase64: base64Of(field.field),
  }
})

/* ── XDEL ─────────────────────────────────────────────── */

/** 确认框里的 ID 清单：几千个 ID 全列出来没人看，只列开头几个。 */
function idsPreview(ids: string[]): string {
  const head = ids.slice(0, 5).join('  ')
  return ids.length > 5 ? t.stream.idsPreviewMore(head, ids.length - 5) : head
}

/** 删掉了的行从表里拿走，勾选与当前行里的也拿走。 */
function dropRows(gone: ReadonlySet<string>) {
  if (!gone.size) return
  entries.value = entries.value.filter((entry) => !gone.has(entry.id))
  checked.value = new Set([...checked.value].filter((id) => !gone.has(id)))
  if (current.value !== null && gone.has(current.value)) current.value = null
}

async function deleteChecked() {
  if (props.readonly || deleting.value) return
  // 按表里的顺序取，确认框里列出的 ID 才和屏幕上一致
  const ids = entries.value.filter((entry) => checked.value.has(entry.id)).map((entry) => entry.id)
  if (!ids.length) return
  if (ids.length > MAX_DELETE_IDS) {
    ui.notify('warn', t.stream.delete.tooMany(MAX_DELETE_IDS), t.stream.delete.tooManyHint)
    return
  }

  const mine = epoch
  deleting.value = true
  try {
    // 确认前重读一次：警告要反映此刻的 PEL，不是打开这个 key 时的
    const state = await loadGroups()
    const warning = warningOf(state)
    // 等待期间表被刷新或换了排序：勾选已经清空，不能再删一批屏幕上已经看不到勾选的行
    if (mine !== epoch) return

    if (!refPolicyBlocked.value) {
      // 有消费组（或不知道有没有）时策略才有区别，不论设置都弹带策略的对话框；
      // 没有消费组时三种策略结果一样，同 XDEL 跟随 confirmDelete
      const hasGroups = state.status !== 'ok' || state.groups.length > 0
      if (settings.state.confirmDelete || warning || hasGroups) {
        deleteTarget.value = { ids, groups: state }
        return
      }
      let outcomes: StreamDeleteOutcome[]
      try {
        outcomes = await deleteStreamEntriesByPolicy(props.sessionId, props.keyName, ids, 'keepRef')
      } catch (error) {
        ui.notifyError(error, t.common.deleteFailed)
        if (!REJECTED_BEFORE_DELETE.has(toFault(error).code)) await reload()
        return
      }
      onPolicyDeleted(ids, outcomes)
      return
    }

    // 有待确认消息（或者不知道有没有）时，不论设置都要确认：这句话必须被看到
    if (settings.state.confirmDelete || warning) {
      const ok = await ui.confirm({
        title: t.stream.delete.title,
        body: warning ? t.stream.delete.irreversibleWithWarning(warning) : t.stream.delete.irreversible,
        detail: idsPreview(ids),
        confirmText: t.stream.delete.submit(ids.length),
        danger: true,
      })
      if (!ok) return
    }

    let deleted: number
    try {
      deleted = await deleteStreamEntries(props.sessionId, props.keyName, ids)
    } catch (error) {
      ui.notifyError(error, t.common.deleteFailed)
      // 分块删除可能中途失败（或第一块超时却已在服务端执行），表里哪些还在说不准，整体重读
      if (!REJECTED_BEFORE_DELETE.has(toFault(error).code)) await reload()
      return
    }

    // 勾中的这些不论是被这次删掉、还是先一步被别处删掉，服务端上都已经没有了
    dropRows(new Set(ids))
    checked.value = new Set()
    if (total.value !== null) total.value = Math.max(0, total.value - deleted)

    if (deleted < ids.length) {
      ui.notify('warn', t.stream.deleted(deleted), t.stream.delete.othersGone(ids.length - deleted))
    } else {
      ui.notify('ok', t.stream.deleted(deleted))
    }
    emit('changedInPlace')
  } finally {
    deleting.value = false
  }
}

/**
 * 带策略的删除对话框的快照：勾选的 ID（表里的顺序）与确认前重读得到的消费组状态。
 * 存状态而不是警告的句子：警告在渲染时由它生成（`warningOf`）。
 */
const deleteTarget = shallowRef<{ ids: string[]; groups: GroupsState } | null>(null)

/**
 * XDELEX 成功：只移除真正不在了的行（`deleted`，以及 `missing` —— 已经被别处删掉，服务端上同样没有了），
 * `referenced` 的条目还在，行留着。按 ID 移除，不看重读代数：对话框开着时表被重读过也一样对。
 */
function onPolicyDeleted(ids: string[], outcomes: StreamDeleteOutcome[]) {
  deleteTarget.value = null
  const counts = countOutcomes(outcomes)
  dropRows(new Set(idsWithOutcome(ids, outcomes, ['deleted', 'missing'])))
  checked.value = new Set()
  if (total.value !== null) total.value = Math.max(0, total.value - counts.deleted)
  const note = entryDeleteNote(counts)
  ui.notify(note.level, note.title, note.detail)
  emit('changedInPlace')
}

/** 对话框里已经写出了错误；可能已经删了一部分的（中途失败、超时）整体重读，对话框留着可以重试。 */
function onPolicyDeleteFailed(code: string) {
  if (!REJECTED_BEFORE_DELETE.has(code)) void reload()
}

/* ── 消费组页的确认并删除 ─────────────────────────────── */

/**
 * 消费组页的 XACKDEL 删掉了这些条目：已加载的行就地移除，不重读 —— 翻到第几页就是用户正在看的位置，
 * 同 XDEL。计数重取 XLEN 而不是减去条数：确认并删除对条目早已不在的悬空引用同样回「删掉了」，
 * 按条数减会多减。
 */
async function onEntriesDeletedByGroup(ids: string[]) {
  dropRows(new Set(ids))
  const mine = epoch
  try {
    const page = await getStreamEntries(props.sessionId, props.keyName, '+', '+', 1, false)
    if (mine === epoch) total.value = page.total
  } catch {
    // 静默：行已经移除，计数差几条刷新就能对上
  }
  emit('changedInPlace')
}

/* ── XADD ─────────────────────────────────────────────── */

const addOpen = ref(false)

/**
 * 追加本身已经成功，之后只是把新条目补进表里：取回失败不能报成「追加失败」，只更新计数。
 * 位置在取回之后才算 —— `epoch` 没变说明排序没切过，但 `complete` 可能在等待中变了。
 */
async function onAdded(id: string) {
  addOpen.value = false
  ui.notify('ok', t.stream.add.added, id)

  const mine = epoch
  let page: StreamPage | null = null
  try {
    page = await getStreamEntries(props.sessionId, props.keyName, id, id, 1, false)
  } catch {
    // 静默：成功提示已经发了，表里缺这一条不影响什么，刷新就能看到
  }

  // 取回途中刷新或切换了排序：新表是追加之后读的，本来就带着它
  if (mine === epoch) {
    const entry = page?.entries.find((candidate) => candidate.id === id)
    const alreadyLoaded = entries.value.some((row) => row.id === id)
    if (entry) {
      const next = insertStreamEntry(entries.value, entry, streamInsertPosition(reversed.value, complete.value))
      if (next) entries.value = next
    }
    if (page) {
      // 后端带回的 XLEN 比「+1」准：取回途中别处也可能写过
      total.value = page.total
    } else if (total.value !== null && !alreadyLoaded) {
      // 已经在表里，说明是哪次续页带回来的，那一页的 XLEN 已经算上了它
      total.value += 1
    }
  }
  emit('changedInPlace')
}

/* ── XTRIM ────────────────────────────────────────────── */

const trimOpen = ref(false)
const trimOpening = ref(false)

/** MINID 的参照：已加载范围内最早的那条。最新在前时在表尾。 */
const earliestLoadedId = computed(() => {
  const list = entries.value
  if (!list.length) return null
  return (reversed.value ? list[list.length - 1] : list[0])?.id ?? null
})

/** 打开前重读一次消费组，与 XDEL 同理：警告要反映此刻的 PEL。 */
async function openTrim() {
  if (props.readonly || trimOpening.value) return
  trimOpening.value = true
  try {
    await loadGroups()
    trimOpen.value = true
  } finally {
    trimOpening.value = false
  }
}

function onTrimmed(deleted: number) {
  trimOpen.value = false
  ui.notify('ok', deleted ? t.stream.deleted(deleted) : t.stream.trim.nothingDeleted)
  emit('changed')
}
</script>

<template>
  <div class="subtabs">
    <button class="subtab" :class="{ 'is-active': tab === 'entries' }" @click="tab = 'entries'">
      {{ t.stream.tabs.entries }}
      <!-- 总数是 XLEN；还没取到时退回已加载数，没读完要带 + -->
      <span class="count-pill">
        {{ total !== null ? formatCount(total) : `${formatCount(entries.length)}${complete ? '' : '+'}` }}
      </span>
    </button>
    <button class="subtab" :class="{ 'is-active': tab === 'groups' }" @click="tab = 'groups'">
      {{ t.stream.tabs.groups }}
      <span v-if="groupsState.status === 'ok'" class="count-pill">{{ groups.length }}</span>
    </button>
  </div>

  <template v-if="tab === 'entries'">
    <div class="toolbar">
      <Btn size="sm" :icon="reversed ? 'arrow-down' : 'arrow-up'" @click="toggleOrder">
        {{ reversed ? t.stream.toolbar.newestFirst : t.stream.toolbar.oldestFirst }}
      </Btn>
      <span class="muted num" style="font-size: var(--fs-11)">
        {{
          total !== null
            ? t.stream.toolbar.loadedOfTotal(entries.length, total)
            : t.stream.toolbar.loaded(entries.length)
        }}
      </span>
      <Btn
        v-if="!complete"
        size="sm"
        :icon="loading ? 'loader' : 'chevron-down'"
        :disabled="loading"
        @click="loadMore"
      >
        {{ loading ? t.common.loading : t.common.loadMore }}
      </Btn>
      <span class="spacer" />
      <Btn size="sm" icon="refresh" @click="reload">{{ t.common.refresh }}</Btn>
      <!-- 写入口与其它视图一致：只读会话下置灰并说明，不隐藏 -->
      <Btn
        size="sm"
        :icon="trimOpening ? 'loader' : 'scissors'"
        :disabled="readonly || trimOpening"
        :title="readonly ? t.stream.readonlyHint : undefined"
        @click="openTrim"
      >
        {{ t.stream.toolbar.trim }}
      </Btn>
      <Btn
        size="sm"
        icon="plus"
        :disabled="readonly"
        :title="readonly ? t.stream.readonlyHint : undefined"
        @click="addOpen = true"
      >
        {{ t.stream.toolbar.add }}
      </Btn>
    </div>

    <div v-if="emptyStream" class="emptyline">
      <Icon name="list" :size="16" />
      <span>{{ t.stream.emptyStream }}</span>
    </div>

    <template v-else>
      <VirtualTable
        v-model:selected="checked"
        :rows="entries"
        :columns="entryColumns"
        :row-key="(row) => row.id"
        :selected-key="current"
        selectable
        @row-click="current = $event.id"
      >
        <!-- Stream ID 是数据，必须等宽 -->
        <template #id="{ row }">
          <span class="k">{{ row.id }}</span>
        </template>
        <template #fields="{ row }">
          <span class="v">{{ fieldSummary(row) }}</span>
        </template>
        <template #count="{ row }">
          <span class="v num">{{ row.fields.length }}</span>
        </template>
      </VirtualTable>

      <!-- 插在表格与抽屉之间，不是浮层。只读会话下勾选照常可用（选中不是写操作），只有删除置灰。 -->
      <div v-if="checked.size" class="dt-bulkbar">
        <span class="count"><template v-for="(part, i) in markedParts(t.stream.bulk.selected(checked.size))" :key="i"><b v-if="part.mark">{{ part.text }}</b><template v-else>{{ part.text }}</template></template></span>
        <!-- 勾的只可能是已加载的行 -->
        <span class="scope">{{ t.stream.bulk.scope(entries.length) }}</span>
        <span class="spacer" />
        <Btn
          size="sm"
          variant="dangerSolid"
          icon="trash"
          :disabled="readonly || deleting"
          :title="readonly ? t.stream.readonlyHint : undefined"
          @click="deleteChecked"
        >
          {{ t.stream.delete.submit(checked.size) }}
        </Btn>
        <Btn size="sm" variant="ghost" @click="checked = new Set()">{{ t.common.clearSelection }}</Btn>
      </div>

      <!-- 解码只解不编：Stream 不能改已有条目，抽屉里没有编辑入口 -->
      <ValueDrawer
        :title="drawerTitle"
        :value="selectedField ? selectedField.value : null"
        :session-id="sessionId"
        :target="drawerTarget"
      >
        <template #above-value>
          <!-- 字段小表不虚拟化：一条 entry 的字段数由生产者决定，通常是个位数 -->
          <table v-if="selectedEntry" class="dt stream-fields">
            <thead>
              <tr>
                <th class="sf-name">{{ t.stream.drawer.field }}</th>
                <th>{{ t.stream.drawer.value }}</th>
                <th class="sf-size r">{{ t.stream.drawer.size }}</th>
              </tr>
            </thead>
            <tbody>
              <tr
                v-for="(field, index) in selectedEntry.fields"
                :key="index"
                :class="{ 'is-sel': index === fieldIndex }"
                @click="pickField(index)"
              >
                <td><span class="k">{{ textOf(field.field) }}</span></td>
                <td><ValuePreview :value="field.value" /></td>
                <td class="sf-size r">{{ formatBytes(fieldBytes(field.value)) }}</td>
              </tr>
            </tbody>
          </table>
        </template>
      </ValueDrawer>
    </template>
  </template>

  <!-- v-show 而不是 v-if：切回条目页再回来，选中的组、分段与筛选都还在 -->
  <StreamGroupsPanel
    v-show="tab === 'groups'"
    :session-id="sessionId"
    :key-name="keyName"
    :readonly="readonly"
    :groups-state="groupsState"
    :reload-groups="loadGroups"
    @entries-deleted="onEntriesDeletedByGroup"
    @entries-stale="reloadEntries"
    @changed-in-place="emit('changedInPlace')"
  />

  <!-- Dlg 自带 Portal，放在哪儿都浮在最上层；放在子标签的条件外，切到消费组也不会把对话框卸掉 -->
  <StreamAddDialog
    v-if="addOpen"
    :session-id="sessionId"
    :key-name="keyName"
    @close="addOpen = false"
    @added="onAdded"
  />
  <StreamDeleteDialog
    v-if="deleteTarget"
    :session-id="sessionId"
    :key-name="keyName"
    :ids="deleteTarget.ids"
    :pending-warning="warningOf(deleteTarget.groups)"
    @close="deleteTarget = null"
    @deleted="onPolicyDeleted"
    @failed="onPolicyDeleteFailed"
  />
  <StreamTrimDialog
    v-if="trimOpen"
    :session-id="sessionId"
    :key-name="keyName"
    :earliest-loaded-id="earliestLoadedId"
    :pending-warning="pendingWarning"
    @close="trimOpen = false"
    @trimmed="onTrimmed"
  />
</template>
