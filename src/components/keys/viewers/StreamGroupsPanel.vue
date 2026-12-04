<script setup lang="ts">
import type { KeyId } from '@/lib/redisKey'
import { computed, ref, shallowRef, watch } from 'vue'
import Btn from '@/components/ui/Btn.vue'
import Icon from '@/components/ui/Icon.vue'
import Seg from '@/components/ui/Seg.vue'
import VirtualTable, { type Column } from '@/components/ui/VirtualTable.vue'
import StreamAckDeleteDialog from '@/components/dialogs/StreamAckDeleteDialog.vue'
import StreamAutoclaimDialog from '@/components/dialogs/StreamAutoclaimDialog.vue'
import StreamClaimDialog from '@/components/dialogs/StreamClaimDialog.vue'
import StreamGroupCreateDialog from '@/components/dialogs/StreamGroupCreateDialog.vue'
import StreamGroupSetIdDialog from '@/components/dialogs/StreamGroupSetIdDialog.vue'
import StreamNackDialog from '@/components/dialogs/StreamNackDialog.vue'
import { toFault, type AppFault } from '@/api/invoke'
import {
  ackStreamPending,
  deleteStreamConsumer,
  destroyStreamGroup,
  getStreamConsumers,
  getStreamPending,
  getStreamPendingSummary,
} from '@/api/redis'
import { capabilityBlockedReason } from '@/lib/capabilities'
import { formatCount, formatDuration } from '@/lib/format'
import { base64Of, textOf } from '@/lib/redisText'
import {
  ackDeleteNote,
  ackShortfallNote,
  claimShortfallNote,
  formatInactive,
  groupNamed,
  IDLE_UNITS,
  isFatalDeliveries,
  isReleasedEntry,
  MAX_PEL_WRITE_IDS,
  nackShortfallNote,
  parseIdleFilter,
  PENDING_PAGE,
  pendingTotal,
  REJECTED_BEFORE_GROUP_WRITE,
  REJECTED_BEFORE_PEL_WRITE,
  STREAM_KEY_MISSING,
  STREAM_NO_GROUP,
  type GroupsState,
} from '@/lib/streamGroups'
import { countOutcomes, idsWithOutcome } from '@/lib/streamWrite'
import { useSessionsStore } from '@/stores/sessions'
import { useSettingsStore } from '@/stores/settings'
import { useUiStore } from '@/stores/ui'
import type {
  StreamConsumer,
  StreamDeleteOutcome,
  StreamGroup,
  StreamNackMode,
  StreamPendingEntry,
  StreamPendingSummary,
} from '@/types/ipc'

/**
 * Stream 的消费组页：组表 + 选中组的详情（消费者、待确认消息），待确认消息上的确认、认领、释放与
 * 确认并删除，批量认领闲置消息，以及组管理（新建、设置读取位置、删除组、删除消费者）。
 * 见 doc/frontend/stream-viewer.md「消费组页」「确认与认领」「恢复」「确认并删除」「组管理」。
 *
 * 组表的状态归 StreamViewer：条目页删除与裁剪前要重读它来写警告。这里只读 `groupsState`，
 * 刷新时调 `reloadGroups`；选中的组与详情是这一页自己的。
 */
const props = defineProps<{
  sessionId: string
  keyName: KeyId
  /** 会话只读：勾选照常可用，确认、认领与组管理置灰 */
  readonly: boolean
  groupsState: GroupsState
  /** StreamViewer 的 `loadGroups`：返回这一次读到的结论，不切回 loading。 */
  reloadGroups: () => Promise<GroupsState>
}>()
const emit = defineEmits<{
  /** 确认并删除删掉了这些条目：条目页把已加载的这几行移除，见 doc/frontend/stream-viewer.md「确认并删除」。 */
  entriesDeleted: [ids: string[]]
  /** 确认并删除中途失败：哪些条目已经删了说不准，条目页整体重读条目（不动消费组）。 */
  entriesStale: []
  /**
   * 这一页对这个 key 写成功了（或中途失败、前几块已经生效）：StreamViewer 转发成 `changedInPlace`，
   * KeyTab 据此把预览页转正、重取元信息。确认并删除真的删了条目时走 `entriesDeleted`，不再发这个。
   */
  changedInPlace: []
}>()

const sessions = useSessionsStore()
const settings = useSettingsStore()
const ui = useUiStore()

const groups = computed(() => (props.groupsState.status === 'ok' ? props.groupsState.groups : []))

/** 选中的组，按 `base64Of(name)` 记：组名是任意字节，也是发回服务端的参数（`groupBase64`）。 */
const selectedKey = ref<string | null>(null)
const selectedGroup = computed(() =>
  selectedKey.value === null ? null : (groups.value.find((group) => base64Of(group.name) === selectedKey.value) ?? null),
)

/** 选中时组表让出空间：最多露这么多行，其余滚动。组通常只有几个。 */
const CAPPED_GROUP_ROWS = 5

const groupColumns: Column[] = [
  { key: 'name', label: '消费组', width: 220 },
  { key: 'consumers', label: '消费者', width: 80, align: 'right' },
  { key: 'pending', label: '待确认', width: 90, align: 'right' },
  {
    key: 'entriesRead',
    label: '已读条目',
    width: 100,
    align: 'right',
    title: '这个组读过的条目数（entries-read）。回复里没有时显示 —',
  },
  {
    key: 'lag',
    label: '滞后',
    width: 90,
    align: 'right',
    title: '还没投递给这个组的条目数（lag）。服务端算不出（例如删过条目）或回复里没有时显示 —',
  },
  { key: 'lastDeliveredId', label: '最后投递 ID', grow: true },
]

const consumerColumns: Column[] = [
  { key: 'name', label: '消费者', grow: true },
  { key: 'pending', label: '待确认', width: 90, align: 'right' },
  {
    key: 'idle',
    label: '闲置',
    width: 130,
    align: 'right',
    title: '服务端的 idle 原值：新版本是距上次尝试读取或认领，老版本是距上次被投递',
  },
  {
    key: 'inactive',
    label: '未活跃',
    width: 130,
    align: 'right',
    title: '距上次成功读取或认领（inactive）。「从未」= 还没有成功过；回复里没有这一项时显示 —',
  },
  { key: 'actions', label: '', width: 68, align: 'right' },
]

const pendingColumns: Column[] = [
  { key: 'id', label: 'ID', width: 200 },
  { key: 'consumer', label: '持有者', grow: true },
  {
    key: 'idle',
    label: '闲置',
    width: 130,
    align: 'right',
    title: '距这条消息上次被投递或认领。被释放（XNACK）的写「可立即认领」',
  },
  { key: 'deliveries', label: '投递次数', width: 100, align: 'right' },
]

/* ── 详情：消费者与汇总 ───────────────────────────────── */

type Loaded<T> = { status: 'loading' } | { status: 'ok'; value: T } | { status: 'error'; fault: AppFault }

const segment = ref<'consumers' | 'pending'>('consumers')
const segmentOptions = [
  { value: 'consumers', label: '消费者' },
  { value: 'pending', label: '待确认消息' },
]

const consumersState = shallowRef<Loaded<StreamConsumer[]>>({ status: 'loading' })
const summaryState = shallowRef<Loaded<StreamPendingSummary>>({ status: 'loading' })

const consumers = computed(() => (consumersState.value.status === 'ok' ? consumersState.value.value : []))
const summary = computed(() => (summaryState.value.status === 'ok' ? summaryState.value.value : null))

/**
 * 详情代数：换组、刷新、回到未选中都递增。回复回来时代数变了，说明它属于另一个组或上一轮，
 * 写进来会把别的组的消费者显示在这个组下面。
 */
let detailEpoch = 0

async function loadConsumers(group: string) {
  const mine = detailEpoch
  try {
    const value = await getStreamConsumers(props.sessionId, props.keyName, group)
    if (mine === detailEpoch) consumersState.value = { status: 'ok', value }
  } catch (error) {
    if (mine !== detailEpoch) return
    const fault = toFault(error)
    if (!(await handleGone(fault.code))) consumersState.value = { status: 'error', fault }
  }
}

async function loadSummary(group: string) {
  const mine = detailEpoch
  try {
    const value = await getStreamPendingSummary(props.sessionId, props.keyName, group)
    if (mine === detailEpoch) summaryState.value = { status: 'ok', value }
  } catch (error) {
    if (mine !== detailEpoch) return
    const fault = toFault(error)
    if (!(await handleGone(fault.code))) summaryState.value = { status: 'error', fault }
  }
}

/* ── 详情：待确认消息（PEL 明细）─────────────────────── */

/** 持有者筛选：`base64Of(consumer.name)`，`''` = 全部。 */
const holder = ref('')
/** 正在筛的消费者的显示名。消费者列表刷新后它可能不在了，仍要说得出筛的是谁。 */
const holderLabel = ref('')
const idleText = ref('')
const idleUnit = ref<number>(IDLE_UNITS[0].value)

const idleFilter = computed(() => parseIdleFilter(idleText.value, idleUnit.value))
/**
 * 生效的最小闲置时间（毫秒，`null` = 不筛）。输入不合法（如 `1.5`）时保留上一个合法值、不重读：
 * 悄悄去掉筛选会让人以为表里是筛过的。输入旁写出错误，并说清表里实际是什么筛选。
 * 筛选由后端逐批读出后做，所有版本可用，见 doc/backend/ipc-contract.md「Stream 消费组读取」。
 */
const minIdleMs = ref<number | null>(null)
watch(idleFilter, (filter) => {
  if (filter.ok) minIdleMs.value = filter.ms
})
/**
 * 批量认领、释放、确认并删除各自依赖一项能力；不可用时入口置灰，原因原样用后端的 reason，
 * 写在看得见的地方（`blockedNotes`），不只放在悬停提示里。
 */
const autoclaimBlocked = computed(() =>
  capabilityBlockedReason(sessions.sessions.get(props.sessionId)?.capabilities, 'xautoclaim'),
)
const nackBlocked = computed(() =>
  capabilityBlockedReason(sessions.sessions.get(props.sessionId)?.capabilities, 'xnack'),
)
const ackDeleteBlocked = computed(() =>
  capabilityBlockedReason(sessions.sessions.get(props.sessionId)?.capabilities, 'xackdel'),
)

/**
 * 被能力挡住的入口各写一行「「入口」不可用：reason」。只读会话下不写：那时入口本来就因为只读置灰，
 * 再列一串能力原因是噪音。
 */
function blockedNotes(entries: [label: string, reason: string | null][]): string[] {
  if (props.readonly) return []
  return entries.flatMap(([label, reason]) => (reason ? [`「${label}」不可用：${reason}`] : []))
}
const headBlockedNotes = computed(() => blockedNotes([['认领闲置消息…', autoclaimBlocked.value]]))
const bulkBlockedNotes = computed(() =>
  blockedNotes([
    ['释放…', nackBlocked.value],
    ['确认并删除…', ackDeleteBlocked.value],
  ]),
)
const holderBase64 = computed(() => (holder.value === '' ? null : holder.value))

/**
 * 下拉的选项：消费者列表。正在筛的消费者已经不在列表里（被删了）时仍保留它一项，
 * 否则下拉会显示成「全部」，而表里是按一个看不见的条件筛过的。
 */
const holderOptions = computed(() => {
  const options = consumers.value.map((consumer) => ({
    value: base64Of(consumer.name),
    label: `${textOf(consumer.name)}（${formatCount(consumer.pending)}）`,
  }))
  if (holder.value !== '' && !options.some((option) => option.value === holder.value)) {
    options.push({ value: holder.value, label: `${holderLabel.value}（已不存在）` })
  }
  return options
})

/**
 * PEL 可能有几十万条，行数组用 shallowRef：逐行深度响应式在这个量级上是纯开销。
 * 续页**换一个新数组**，不要 `push` + `triggerRef`：VirtualTable 拿到的还是同一个数组引用，
 * 它的 `rows.length` / `keys` 不会重算，第二页起就不显示了。
 */
const pendingRows = shallowRef<StreamPendingEntry[]>([])
/**
 * 下一页从哪里接着读：后端回的 `next`（这次扫描到的最后一个 ID），续页以 `(next` 开排他。
 * 按闲置筛选时一次调用的扫描量有上限，页可能不满甚至是空的，所以读没读完只看它。
 */
const pendingNext = ref<string | null>(null)
const pendingComplete = ref(false)
const pendingLoading = ref(false)
/** 第一页就读失败时在表的位置写出来；续页失败只发通知，已加载的行留着。 */
const pendingFault = shallowRef<AppFault | null>(null)
/**
 * 勾中的 PEL 条目 ID，只可能是已加载的行。与「当前行」是两套状态（这张表没有当前行），
 * 见 doc/frontend/key-browser.md「多选」。表换一批（改筛选、刷新、换组）时清空，「加载更多」不清。
 */
const checked = ref(new Set<string>())
/** 勾中的行，按表里的顺序：确认框与认领对话框里列出的 ID 才和屏幕上一致。 */
const checkedEntries = computed(() => pendingRows.value.filter((entry) => checked.value.has(entry.id)))

/**
 * PEL 代数：换组、刷新、改筛选都递增。续页回来时代数变了，说明表已经按别的条件重读过，
 * 把旧条件的一页拼上去会得到一张混着两种筛选的表。
 */
let pendingEpoch = 0
/** 当前这张表是按什么筛选读的，改筛选的 watch 据此判断要不要重读。 */
let appliedFilter = ''
const filterSignature = computed(() => `${holderBase64.value ?? ''}|${minIdleMs.value ?? ''}`)

const total = computed(() => pendingTotal(summary.value, holderBase64.value, minIdleMs.value))
const filtered = computed(() => holderBase64.value !== null || minIdleMs.value !== null)

function resetPending() {
  pendingEpoch += 1
  appliedFilter = filterSignature.value
  pendingRows.value = []
  pendingNext.value = null
  checked.value = new Set()
  pendingComplete.value = false
  pendingLoading.value = false
  pendingFault.value = null
  void loadMorePending()
}

async function loadMorePending() {
  const group = selectedKey.value
  if (group === null || pendingLoading.value || pendingComplete.value) return
  const mine = pendingEpoch
  pendingLoading.value = true
  try {
    // 与条目分页同一个语义：续页从 `next` 开排他，`(` 由后端换成相邻 ID（5.x / 6.0 不认 `(`）
    const next = pendingNext.value
    const page = await getStreamPending(props.sessionId, props.keyName, group, {
      start: next === null ? '-' : `(${next}`,
      end: '+',
      count: PENDING_PAGE,
      consumerBase64: holderBase64.value,
      minIdleMs: minIdleMs.value,
    })
    if (mine !== pendingEpoch) return
    if (page.entries.length) pendingRows.value = [...pendingRows.value, ...page.entries]
    pendingNext.value = page.next
    pendingComplete.value = page.next === null
  } catch (error) {
    if (mine !== pendingEpoch) return
    const fault = toFault(error)
    if (await handleGone(fault.code)) return
    // 不置 complete：「加载更多」留着可以重试
    if (pendingRows.value.length) ui.notifyError(fault, '读取待确认消息失败')
    else pendingFault.value = fault
  } finally {
    if (mine === pendingEpoch) pendingLoading.value = false
  }
}

watch(filterSignature, (signature) => {
  if (selectedKey.value !== null && signature !== appliedFilter) resetPending()
})

function pickHolder(value: string) {
  const consumer = consumers.value.find((candidate) => base64Of(candidate.name) === value)
  // 选的是「已不存在」那一项时 consumer 找不到，名字沿用原来的
  if (consumer) holderLabel.value = textOf(consumer.name)
  holder.value = value
}

/* ── 选中与失效 ───────────────────────────────────────── */

function openDetail(group: string) {
  detailEpoch += 1
  consumersState.value = { status: 'loading' }
  summaryState.value = { status: 'loading' }
  void loadConsumers(group)
  void loadSummary(group)
  resetPending()
}

function selectGroup(key: string) {
  if (key === selectedKey.value) return
  selectedKey.value = key
  // 持有者是别的组的消费者，换组就作废；闲置阈值与组无关，留着
  holder.value = ''
  holderLabel.value = ''
  openDetail(key)
}

function clearSelection() {
  selectedKey.value = null
  detailEpoch += 1
  pendingEpoch += 1
  consumersState.value = { status: 'loading' }
  summaryState.value = { status: 'loading' }
  pendingRows.value = []
  pendingNext.value = null
  checked.value = new Set()
  pendingComplete.value = false
  pendingLoading.value = false
  pendingFault.value = null
  holder.value = ''
  holderLabel.value = ''
}

/**
 * 读详情或写时发现对象不在了：组被别处删掉（`stream_no_group`），或 key 被删掉（`stream_key_missing`；
 * `XPENDING` 对不存在的 key 回的也是 `stream_no_group`）。回到未选中并重读组表 ——
 * key 真的没了时，StreamViewer 从组表的读取结论里认出来，交给 KeyTab 切到失效态，这里不再多报一条。
 *
 * `group` 是撞上这个错误的那次请求针对的组（默认当前选中的）。只在它仍是选中的组时回到未选中：
 * 等待期间用户可能已经换到了别的组，A 组的过期回复不能把选中的 B 组清掉。
 */
async function handleGone(code: string, group: string | null = selectedKey.value, label?: string): Promise<boolean> {
  if (code !== STREAM_NO_GROUP && code !== STREAM_KEY_MISSING) return false
  const known = group === null ? null : groupNamed(groups.value, group)
  const name = label ?? (known ? textOf(known.name) : '')
  if (group === null || selectedKey.value === group) clearSelection()
  const state = await props.reloadGroups()
  const keyGone = state.status === 'error' && state.fault.code === STREAM_KEY_MISSING
  if (!keyGone) ui.notify('warn', '消费组已不存在，可能刚被别处删除', name || undefined)
  return true
}

/**
 * 组表换了一批（刷新、条目页删除前的重读）：选中的组不在了就回到未选中。
 * 不报通知 —— 组表上已经看得到它没了；详情读取撞上的那一种由 `handleGone` 报。
 */
watch(
  () => props.groupsState,
  (state) => {
    if (state.status === 'ok' && selectedKey.value !== null && !selectedGroup.value) clearSelection()
  },
)

const refreshing = ref(false)

/** 刷新组表的同时刷新详情：待确认数、持有者、闲置时间都在变。 */
async function refresh() {
  if (refreshing.value) return
  refreshing.value = true
  try {
    const group = selectedKey.value
    if (group !== null) {
      // 不切回 loading：消费者表与汇总留着旧值直到新的回来，不闪
      detailEpoch += 1
      void loadConsumers(group)
      void loadSummary(group)
      resetPending()
    }
    await props.reloadGroups()
  } finally {
    refreshing.value = false
  }
}

/* ── 确认与认领 ───────────────────────────────────────── */

/**
 * 写成功（或可能写了一部分）之后重读组表、消费者、汇总与 PEL：持有者、闲置时间、待确认数都变了，
 * 就地改算不准。返回这个组是否还在 —— `XACK` 对不存在的组回 0 而不报错，只有重读组表才认得出来。
 * `name` 由调用方先记下：组不在了之后 `selectedGroup` 已经找不到它。
 */
async function reloadAfterWrite(group: string, name: string): Promise<boolean> {
  const state = await props.reloadGroups()
  const keyGone = state.status === 'error' && state.fault.code === STREAM_KEY_MISSING
  const groupGone = state.status === 'ok' && !state.groups.some((candidate) => base64Of(candidate.name) === group)
  if (keyGone || groupGone) {
    // 组表的 watch 可能已经回到未选中了
    if (selectedKey.value === group) clearSelection()
    // key 没了由 StreamViewer 发 vanished，这里不再多报一条
    if (groupGone) ui.notify('warn', '消费组已不存在，可能刚被别处删除', name || undefined)
    return false
  }
  if (selectedKey.value === group) {
    detailEpoch += 1
    void loadConsumers(group)
    void loadSummary(group)
    resetPending()
  }
  return true
}

/**
 * 对这个 key 写成功了：告诉 KeyTab 转正、重取元信息（StreamViewer 转发）。按 KeyTab 的判据，
 * 「对这个 key 动过手」就算，消费组上的写也是；中途失败（`*_partial`）前几块已经生效，同样算。
 * 第一块就失败、结果未知的不算 —— 不知道动没动。
 */
function wrote() {
  emit('changedInPlace')
}

function isPartialFault(code: string): boolean {
  return code.startsWith('redis.stream_') && code.endsWith('_partial')
}

/** 确认框里的 ID 清单：几千个 ID 全列出来没人看，只列开头几个。 */
function idsPreview(ids: string[]): string {
  const head = ids.slice(0, 5).join('  ')
  return ids.length > 5 ? `${head}  …另 ${formatCount(ids.length - 5)} 条` : head
}

function tooMany(count: number, verb: string): boolean {
  if (count <= MAX_PEL_WRITE_IDS) return false
  ui.notify('warn', `一次最多${verb} ${formatCount(MAX_PEL_WRITE_IDS)} 条消息`, '请减少勾选。')
  return true
}

const acking = ref(false)

/**
 * XACK 勾选的条目。**不论设置 `confirmDelete` 都弹确认**：消息从 PEL 移除后不会再投递给这个组的任何消费者，
 * 不可撤销，而且看上去不像删除（消息本身还在），顺手一点最容易出事。
 */
async function ackChecked() {
  const group = selectedKey.value
  const name = selectedGroup.value ? textOf(selectedGroup.value.name) : ''
  if (props.readonly || acking.value || group === null) return
  const ids = checkedEntries.value.map((entry) => entry.id)
  if (!ids.length || tooMany(ids.length, '确认')) return

  const mine = pendingEpoch
  acking.value = true
  try {
    const ok = await ui.confirm({
      title: '确认消息（XACK）',
      body:
        `这 ${formatCount(ids.length)} 条消息会从消费组「${name}」的待确认列表移除，之后不会再投递给这个组的任何消费者，` +
        '不可撤销。消息本身不删，仍留在 Stream 里。',
      detail: idsPreview(ids),
      confirmText: `确认 ${formatCount(ids.length)} 条`,
      danger: true,
    })
    if (!ok) return
    // 等待期间表被重读（刷新、改筛选、换组）：勾选已被清空，不能再确认一批屏幕上看不到勾选的行
    if (mine !== pendingEpoch) return

    let acked: number
    try {
      acked = await ackStreamPending(props.sessionId, props.keyName, group, ids)
    } catch (error) {
      const fault = ui.notifyError(error, '确认失败')
      if (isPartialFault(fault.code)) wrote()
      // 分块发送可能中途失败（或第一块超时却已在服务端执行），PEL 里哪些还在说不准，整体重读
      if (!REJECTED_BEFORE_PEL_WRITE.has(fault.code)) await reloadAfterWrite(group, name)
      return
    }
    wrote()
    if (!(await reloadAfterWrite(group, name))) return
    const note = ackShortfallNote(ids.length - acked)
    ui.notify(note ? 'warn' : 'ok', `已确认 ${formatCount(acked)} 条消息`, note ?? undefined)
  } finally {
    acking.value = false
  }
}

/**
 * 认领对话框打开时的快照：对话框开着时表可能被重读（认领失败后的重读会清空勾选），
 * 对话框要的是打开时勾的那些。
 */
const claimTarget = shallowRef<{ group: StreamGroup; entries: StreamPendingEntry[] } | null>(null)

function openClaim() {
  const group = selectedGroup.value
  if (props.readonly || !group) return
  const entries = checkedEntries.value
  if (!entries.length || tooMany(entries.length, '认领')) return
  claimTarget.value = { group, entries }
}

async function onClaimed(ids: string[], consumer: string) {
  const target = claimTarget.value
  claimTarget.value = null
  if (!target) return
  wrote()
  if (!(await reloadAfterWrite(base64Of(target.group.name), textOf(target.group.name)))) return
  const note = claimShortfallNote(target.entries.length - ids.length)
  ui.notify(note ? 'warn' : 'ok', `已把 ${formatCount(ids.length)} 条消息认领给「${consumer}」`, note ?? undefined)
}

/**
 * 改 PEL 的对话框（认领、批量认领、确认并删除）失败：对话框里已经写出了错误，这里只管失效与重读。
 * 组或 key 不在了就关窗走失效路径；其余可能已经写了一部分，重读，对话框留着可以重试
 * （这几种重复执行都无害；释放不是，见 `onNackFailed`）。
 */
async function pelDialogFailed(code: string, group: StreamGroup, close: () => void) {
  if (code === STREAM_NO_GROUP || code === STREAM_KEY_MISSING) {
    close()
    await handleGone(code, base64Of(group.name), textOf(group.name))
    return
  }
  if (isPartialFault(code)) wrote()
  if (!REJECTED_BEFORE_PEL_WRITE.has(code)) void reloadAfterWrite(base64Of(group.name), textOf(group.name))
}

function onClaimFailed(code: string) {
  const target = claimTarget.value
  if (target) void pelDialogFailed(code, target.group, () => (claimTarget.value = null))
}

/* ── 恢复：释放（XNACK）与批量认领闲置消息（XAUTOCLAIM） ── */

/** 释放对话框打开时的快照，理由同 `claimTarget`。 */
const nackTarget = shallowRef<{ group: StreamGroup; entries: StreamPendingEntry[] } | null>(null)

function openNack() {
  const group = selectedGroup.value
  if (props.readonly || nackBlocked.value || !group) return
  const entries = checkedEntries.value
  if (!entries.length || tooMany(entries.length, '释放')) return
  nackTarget.value = { group, entries }
}

async function onNacked(released: number, mode: StreamNackMode) {
  const target = nackTarget.value
  nackTarget.value = null
  if (!target) return
  wrote()
  if (!(await reloadAfterWrite(base64Of(target.group.name), textOf(target.group.name)))) return
  const note = nackShortfallNote(target.entries.length - released)
  const title =
    mode === 'fatal'
      ? `已把 ${formatCount(released)} 条消息标记为永久失败`
      : `已释放 ${formatCount(released)} 条消息`
  ui.notify(note ? 'warn' : 'ok', title, note ?? undefined)
}

/**
 * 释放失败。重复释放不是无害的（「不计为失败」每次都再减一次投递次数），所以与别的对话框不同：
 * 只有发命令之前就被拒的（`REJECTED_BEFORE_PEL_WRITE`，什么都没发生）才留在对话框里重试；
 * 其余 —— 中途失败（`stream_nack_partial`）、第一块超时或断线（结果未知）、服务端报错 —— 一律关窗、
 * 通知并重读，让用户先看到重读后的持有者再决定，而不是对着原来那批勾选再点一次。
 */
function onNackFailed(fault: AppFault) {
  const target = nackTarget.value
  if (!target || REJECTED_BEFORE_PEL_WRITE.has(fault.code)) return
  nackTarget.value = null
  const group = base64Of(target.group.name)
  const name = textOf(target.group.name)
  if (fault.code === STREAM_NO_GROUP || fault.code === STREAM_KEY_MISSING) {
    void handleGone(fault.code, group, name)
    return
  }
  if (isPartialFault(fault.code)) wrote()
  ui.notify('danger', '释放没有全部完成，已重新加载待确认消息', fault.text)
  void reloadAfterWrite(group, name)
}

/* ── 确认并删除（XACKDEL） ─────────────────────────────── */

/** 确认并删除对话框打开时的快照，理由同 `claimTarget`；另记打开时还有几个别的组，对话框据此写策略的影响。 */
const ackDeleteTarget = shallowRef<{ group: StreamGroup; entries: StreamPendingEntry[]; otherGroups: number } | null>(
  null,
)

function openAckDelete() {
  const group = selectedGroup.value
  if (props.readonly || ackDeleteBlocked.value || !group) return
  const entries = checkedEntries.value
  if (!entries.length || tooMany(entries.length, '确认并删除')) return
  ackDeleteTarget.value = { group, entries, otherGroups: Math.max(0, groups.value.length - 1) }
}

/**
 * 成功：真正删掉（`deleted`）的条目告诉条目页移除；`missing` 是这个组的待确认列表里没有，条目在不在不知道，
 * `referenced` 的条目还在，这两种都不动条目页。之后照常重读组表、消费者、汇总与 PEL。
 */
async function onAckDeleted(outcomes: StreamDeleteOutcome[]) {
  const target = ackDeleteTarget.value
  ackDeleteTarget.value = null
  if (!target) return
  const removed = idsWithOutcome(
    target.entries.map((entry) => entry.id),
    outcomes,
    ['deleted'],
  )
  // 删了条目时条目页移除行并转发 changedInPlace；只确认、没删时由这里发
  if (removed.length) emit('entriesDeleted', removed)
  else wrote()
  if (!(await reloadAfterWrite(base64Of(target.group.name), textOf(target.group.name)))) return
  const note = ackDeleteNote(countOutcomes(outcomes))
  ui.notify(note.level, note.title, note.detail)
}

function onAckDeleteFailed(code: string) {
  const target = ackDeleteTarget.value
  if (!target) return
  // 可能已经删了一部分条目（中途失败、超时）：条目页说不准哪些行还在，交给它整体重读
  if (!REJECTED_BEFORE_PEL_WRITE.has(code) && code !== STREAM_NO_GROUP && code !== STREAM_KEY_MISSING) {
    emit('entriesStale')
  }
  void pelDialogFailed(code, target.group, () => (ackDeleteTarget.value = null))
}

/** 批量认领对话框的组：它扫的是整个组的 PEL，不看勾选。对话框执行后不关（可能要「继续」）。 */
const autoclaimTarget = shallowRef<StreamGroup | null>(null)

function openAutoclaim() {
  const group = selectedGroup.value
  if (props.readonly || autoclaimBlocked.value || !group) return
  autoclaimTarget.value = group
}

/** 每执行一次就重读：持有者与闲置时间都变了。组在这期间没了就关窗（`reloadAfterWrite` 已经通知）。 */
async function onAutoclaimed() {
  const target = autoclaimTarget.value
  if (!target) return
  wrote()
  if (!(await reloadAfterWrite(base64Of(target.name), textOf(target.name)))) autoclaimTarget.value = null
}

function onAutoclaimFailed(code: string) {
  const target = autoclaimTarget.value
  if (target) void pelDialogFailed(code, target, () => (autoclaimTarget.value = null))
}

/* ── 组管理 ───────────────────────────────────────────── */

/** 一次只做一件组级的事：确认框等待期间再点一次，会叠出第二个确认框。 */
const groupBusy = ref(false)
const createOpen = ref(false)

/** 新建成功：重读组表并选中新组，让用户直接看到它的消费者（还没有）与待确认消息。 */
async function onCreated(group: string) {
  createOpen.value = false
  wrote()
  const state = await props.reloadGroups()
  const created = state.status === 'ok' ? groupNamed(state.groups, group) : null
  if (created) selectGroup(group)
  ui.notify('ok', '已新建消费组', created ? textOf(created.name) : undefined)
}

/** 对话框里已经写出了错误；这里只管失效与重读。 */
async function onCreateFailed(code: string) {
  if (code === STREAM_KEY_MISSING) {
    // key 没了：重读组表，StreamViewer 从结论里认出来发 vanished，这里不再多报
    createOpen.value = false
    await props.reloadGroups()
    return
  }
  // 重名时重读组表：对话框的重名提示跟着组表走，撞上的那个组也出现在表里；超时则可能已经建了
  if (!REJECTED_BEFORE_GROUP_WRITE.has(code)) void props.reloadGroups()
}

/**
 * 组级操作前重读组表，回这个组此刻的样子：确认框与对话框要写出此刻的待确认数与读取位置，
 * 不是选中时的。组不在了就回到未选中并通知，回 `null`。
 */
async function freshGroup(group: string, name: string): Promise<StreamGroup | null> {
  const state = await props.reloadGroups()
  if (state.status !== 'ok') {
    // key 没了由 StreamViewer 发 vanished
    if (state.status === 'error' && state.fault.code !== STREAM_KEY_MISSING) {
      ui.notifyError(state.fault, '读取消费组失败')
    }
    return null
  }
  const found = groupNamed(state.groups, group)
  if (!found) {
    // 组表的 watch 可能已经回到未选中了
    if (selectedKey.value === group) clearSelection()
    ui.notify('warn', '消费组已不存在，可能刚被别处删除', name || undefined)
  }
  return found
}

/** 组级写失败：对象不在了走失效路径，其余发通知；可能已经执行了的（超时等）重读。 */
async function groupWriteFailed(error: unknown, title: string, group: string, name: string) {
  const fault = toFault(error)
  if (await handleGone(fault.code, group, name)) return
  ui.notifyError(fault, title)
  if (!REJECTED_BEFORE_GROUP_WRITE.has(fault.code)) await reloadAfterWrite(group, name)
}

/** 设置读取位置对话框的目标：打开前重读的快照，对话框按它写出当前位置与后果。 */
const setIdTarget = shallowRef<StreamGroup | null>(null)

async function openSetId() {
  const group = selectedKey.value
  const name = selectedGroup.value ? textOf(selectedGroup.value.name) : ''
  if (props.readonly || group === null || groupBusy.value) return
  groupBusy.value = true
  try {
    const fresh = await freshGroup(group, name)
    if (fresh && selectedKey.value === group) setIdTarget.value = fresh
  } finally {
    groupBusy.value = false
  }
}

async function onSetIdDone(position: string) {
  const target = setIdTarget.value
  setIdTarget.value = null
  if (!target) return
  wrote()
  const name = textOf(target.name)
  if (!(await reloadAfterWrite(base64Of(target.name), name))) return
  const where = position === '$' ? '末尾' : position === '0' ? '开头' : position
  ui.notify('ok', `已把消费组「${name}」的读取位置设为${where}`)
}

async function onSetIdFailed(code: string) {
  const target = setIdTarget.value
  if (!target) return
  if (code === STREAM_NO_GROUP || code === STREAM_KEY_MISSING) {
    setIdTarget.value = null
    await handleGone(code, base64Of(target.name), textOf(target.name))
    return
  }
  if (!REJECTED_BEFORE_GROUP_WRITE.has(code)) void reloadAfterWrite(base64Of(target.name), textOf(target.name))
}

/**
 * XGROUP DESTROY 选中的组。**不论设置 `confirmDelete` 都弹确认**，确认前重读组表，
 * 确认框写出此刻的待确认数：整个组连同 PEL 一起丢弃，那些消息之后不会再投递给这个组。
 */
async function destroySelected() {
  const group = selectedKey.value
  const name = selectedGroup.value ? textOf(selectedGroup.value.name) : ''
  if (props.readonly || group === null || groupBusy.value) return
  groupBusy.value = true
  try {
    const fresh = await freshGroup(group, name)
    if (!fresh) return
    const pending =
      fresh.pending > 0
        ? `它此刻有 ${formatCount(fresh.pending)} 条待确认消息，会随组一起丢弃，之后不会再投递给任何消费者。`
        : '它此刻没有待确认消息。'
    const ok = await ui.confirm({
      title: '删除消费组',
      body:
        `消费组「${name}」会连同它的 ${formatCount(fresh.consumers)} 个消费者与待确认列表一起删除，不可撤销。` +
        `${pending}消息本身不删，仍留在 Stream 里。`,
      confirmText: '删除消费组',
      danger: true,
    })
    if (!ok) return

    let existed: boolean
    try {
      existed = await destroyStreamGroup(props.sessionId, props.keyName, group)
    } catch (error) {
      await groupWriteFailed(error, '删除消费组失败', group, name)
      return
    }
    if (existed) wrote()
    if (selectedKey.value === group) clearSelection()
    await props.reloadGroups()
    // 组已经不在时服务端回 0 而不报错
    if (existed) ui.notify('ok', '已删除消费组', name || undefined)
    else ui.notify('warn', '消费组已不存在，可能刚被别处删除', name || undefined)
  } finally {
    groupBusy.value = false
  }
}

const consumerBusy = ref(false)

/**
 * XGROUP DELCONSUMER。它持有的待确认消息会直接从 PEL 抹掉、不转给别人，所以确认前重读消费者：
 * 待确认 > 0 时不论设置都弹、危险样式、提示先认领；= 0 时跟随 `confirmDelete`。
 */
async function deleteConsumer(row: StreamConsumer) {
  const group = selectedKey.value
  const groupName = selectedGroup.value ? textOf(selectedGroup.value.name) : ''
  if (props.readonly || group === null || consumerBusy.value) return
  const consumer = base64Of(row.name)
  const label = textOf(row.name)
  const mine = detailEpoch
  consumerBusy.value = true
  try {
    let fresh: StreamConsumer[]
    try {
      fresh = await getStreamConsumers(props.sessionId, props.keyName, group)
    } catch (error) {
      const fault = toFault(error)
      if (!(await handleGone(fault.code, group, groupName))) ui.notifyError(fault, '读取消费者失败')
      return
    }
    // 等待期间换了组或刷新过：表上已经不是点的那一行了
    if (mine !== detailEpoch) return
    consumersState.value = { status: 'ok', value: fresh }
    const current = fresh.find((candidate) => base64Of(candidate.name) === consumer)
    if (!current) {
      ui.notify('warn', '消费者已不存在，可能刚被别处删除', label)
      await reloadAfterWrite(group, groupName)
      return
    }

    if (current.pending > 0 || settings.state.confirmDelete) {
      const held = formatCount(current.pending)
      const ok = await ui.confirm(
        current.pending > 0
          ? {
              title: '删除消费者',
              body:
                `消费者「${label}」此刻持有 ${held} 条待确认消息。删除它会把这些消息直接从待确认列表抹掉，` +
                '不转给别的消费者，之后不会再投递给这个组的任何消费者，不可撤销。' +
                '要保留它们，先点这一行的「查看持有的消息」，勾选后认领给别的消费者。',
              confirmText: `删除并丢弃 ${held} 条待确认`,
              danger: true,
            }
          : {
              title: '删除消费者',
              body: `消费者「${label}」没有待确认消息，删除后从这个组的消费者列表里移除。`,
              confirmText: '删除',
              danger: true,
            },
      )
      if (!ok || mine !== detailEpoch) return
    }

    let dropped: number
    try {
      dropped = await deleteStreamConsumer(props.sessionId, props.keyName, group, consumer)
    } catch (error) {
      await groupWriteFailed(error, '删除消费者失败', group, groupName)
      return
    }
    wrote()
    if (!(await reloadAfterWrite(group, groupName))) return
    // 比确认时读到的多：这期间它又被投递了消息，用户没看到这个数
    const more = dropped > current.pending
    ui.notify(
      more ? 'warn' : 'ok',
      `已删除消费者「${label}」`,
      dropped > 0 ? `随之丢弃 ${formatCount(dropped)} 条待确认消息${more ? '（比删除前读到的多，这期间它又被投递了消息）' : ''}` : undefined,
    )
  } finally {
    consumerBusy.value = false
  }
}

/** 删除持有消息的消费者之前，先把它持有的筛出来认领给别人：切到待确认消息并按它筛。 */
function showHeld(row: StreamConsumer) {
  segment.value = 'pending'
  pickHolder(base64Of(row.name))
}

/**
 * 选中时组表的高度：表头 + 它的 1px 底边 + 行。表头高与行高都取 table.css 用的同一个变量
 * （`--h-thead`、`--h-row`），改表头或密度时这里跟着变。
 */
const cappedGroupsHeight = computed(
  () => `calc(var(--h-thead) + 1px + ${Math.min(groups.value.length, CAPPED_GROUP_ROWS)} * var(--h-row))`,
)
</script>

<template>
  <div class="sg-panel">
    <div class="toolbar">
      <span v-if="groupsState.status === 'ok' && groups.length && !selectedGroup" class="muted" style="font-size: var(--fs-11)">
        点选一个消费组，查看它的消费者与待确认消息
      </span>
      <span class="spacer" />
      <Btn size="sm" :icon="refreshing ? 'loader' : 'refresh'" :disabled="refreshing" @click="refresh">刷新</Btn>
      <!-- 写入口与条目页一致：只读会话下置灰并说明，不隐藏 -->
      <Btn
        size="sm"
        icon="plus"
        :disabled="readonly"
        :title="readonly ? '该连接为只读模式' : undefined"
        @click="createOpen = true"
      >
        新建消费组…
      </Btn>
    </div>

    <div v-if="groupsState.status === 'loading'" class="emptyline">
      <Icon name="loader" :size="16" />
      <span>正在读取消费组…</span>
    </div>
    <!-- 读不到不等于没有：条目页删除前的警告也据此改口，见 StreamViewer 的 pendingWarning -->
    <div v-else-if="groupsState.status === 'error'" class="emptyline">
      <Icon name="alert-circle" :size="16" />
      <span>消费组信息读取失败</span>
      <span class="stream-groups-error selectable">{{ groupsState.fault.text }}</span>
    </div>
    <div v-else-if="!groups.length" class="emptyline">
      <Icon name="bell" :size="16" />
      <span>这个 Stream 没有消费组</span>
    </div>

    <template v-else>
      <div class="sg-groups" :style="selectedGroup ? { flex: 'none', height: cappedGroupsHeight } : undefined">
        <VirtualTable
          :rows="groups"
          :columns="groupColumns"
          :row-key="(row) => base64Of(row.name)"
          :selected-key="selectedKey"
          @row-click="selectGroup(base64Of($event.name))"
        >
          <template #name="{ row }"><span class="k">{{ textOf(row.name) }}</span></template>
          <template #consumers="{ row }"><span class="v num">{{ formatCount(row.consumers) }}</span></template>
          <template #pending="{ row }">
            <span class="v num" :style="row.pending > 0 ? 'color: var(--warn)' : undefined">
              {{ formatCount(row.pending) }}
            </span>
          </template>
          <template #entriesRead="{ row }">
            <span class="v num">{{ row.entriesRead === null ? '—' : formatCount(row.entriesRead) }}</span>
          </template>
          <template #lag="{ row }">
            <span class="v num">{{ row.lag === null ? '—' : formatCount(row.lag) }}</span>
          </template>
          <template #lastDeliveredId="{ row }"><span class="v">{{ row.lastDeliveredId }}</span></template>
        </VirtualTable>
      </div>

      <section v-if="selectedGroup" class="sg-detail">
        <div class="sg-detail-hd">
          <span class="sg-data sg-detail-name">{{ textOf(selectedGroup.name) }}</span>
          <Seg v-model="segment" :options="segmentOptions" />
          <!-- XPENDING 汇总：整个组的 PEL，不随下面的筛选变 -->
          <span class="sg-summary num">
            <template v-if="summaryState.status === 'loading'">正在读取待确认汇总…</template>
            <template v-else-if="summaryState.status === 'error'">
              <span :title="summaryState.fault.text">待确认汇总读取失败</span>
            </template>
            <template v-else-if="summaryState.value.count === 0">没有待确认消息</template>
            <template v-else>
              待确认共 {{ formatCount(summaryState.value.count) }} 条，ID 范围
              <span class="sg-data">{{ summaryState.value.minId }}</span> …
              <span class="sg-data">{{ summaryState.value.maxId }}</span>
            </template>
          </span>
          <span class="spacer" />
          <!-- 组级操作。入口是普通样式，危险色留给确认框里真正执行的按钮。
               能力不可用时置灰，原因原样用后端的 reason；title 挂在外层，禁用的按钮收不到悬停 -->
          <span class="sg-gate" :title="readonly ? '该连接为只读模式' : (autoclaimBlocked ?? '按闲置时间把整个组的待确认消息转给一个消费者')">
            <Btn size="sm" :disabled="readonly || !!autoclaimBlocked" @click="openAutoclaim">认领闲置消息…</Btn>
          </span>
          <Btn
            size="sm"
            :disabled="readonly || groupBusy"
            :title="readonly ? '该连接为只读模式' : '改这个组接下来从哪条消息开始收'"
            @click="openSetId"
          >
            设置读取位置…
          </Btn>
          <Btn
            size="sm"
            icon="trash"
            :disabled="readonly || groupBusy"
            :title="readonly ? '该连接为只读模式' : undefined"
            @click="destroySelected"
          >
            删除消费组
          </Btn>
          <Btn size="sm" variant="ghost" icon="x" icon-only title="收起详情" @click="clearSelection" />
        </div>
        <div v-if="headBlockedNotes.length" class="blocked-notes is-head">
          <span v-for="note in headBlockedNotes" :key="note">{{ note }}</span>
        </div>

        <!-- 消费者 -->
        <template v-if="segment === 'consumers'">
          <div v-if="consumersState.status === 'loading'" class="emptyline">
            <Icon name="loader" :size="16" />
            <span>正在读取消费者…</span>
          </div>
          <div v-else-if="consumersState.status === 'error'" class="emptyline">
            <Icon name="alert-circle" :size="16" />
            <span>消费者读取失败</span>
            <span class="stream-groups-error selectable">{{ consumersState.fault.text }}</span>
          </div>
          <div v-else-if="!consumers.length" class="emptyline">
            <Icon name="list" :size="16" />
            <span>这个组还没有消费者</span>
          </div>
          <VirtualTable
            v-else
            :rows="consumers"
            :columns="consumerColumns"
            :row-key="(row) => base64Of(row.name)"
            :selected-key="null"
          >
            <template #name="{ row }"><span class="k">{{ textOf(row.name) }}</span></template>
            <template #pending="{ row }">
              <span class="v num" :style="row.pending > 0 ? 'color: var(--warn)' : undefined">
                {{ formatCount(row.pending) }}
              </span>
            </template>
            <template #idle="{ row }"><span class="sg-reading num">{{ formatDuration(row.idleMs) }}</span></template>
            <template #inactive="{ row }">
              <span class="sg-reading num" :class="{ 'is-dim': row.inactiveMs === null || row.inactiveMs < 0 }">
                {{ formatInactive(row.inactiveMs) }}
              </span>
            </template>
            <template #actions="{ row }">
              <span class="rowact">
                <!-- 删除持有消息的消费者前的出路：按它筛出持有的消息，勾选后认领给别人 -->
                <Btn
                  v-if="row.pending > 0"
                  variant="ghost"
                  size="sm"
                  icon="filter"
                  icon-only
                  title="查看持有的消息"
                  @click.stop="showHeld(row)"
                />
                <Btn
                  variant="ghost"
                  size="sm"
                  icon="trash"
                  icon-only
                  :disabled="readonly || consumerBusy"
                  :title="readonly ? '该连接为只读模式' : '删除消费者'"
                  @click.stop="deleteConsumer(row)"
                />
              </span>
            </template>
          </VirtualTable>
        </template>

        <!-- 待确认消息 -->
        <template v-else>
          <div class="toolbar">
            <span class="sg-label">持有者</span>
            <div class="select">
              <select
                class="input sg-holder"
                :class="{ mono: holder !== '' }"
                :value="holder"
                aria-label="按持有者筛选"
                @change="pickHolder(($event.target as HTMLSelectElement).value)"
              >
                <option value="">全部</option>
                <option v-for="option in holderOptions" :key="option.value" :value="option.value">
                  {{ option.label }}
                </option>
              </select>
              <span class="caret"><Icon name="chevron-down" :size="12" /></span>
            </div>
            <span class="sg-idle">
              <span class="sg-label">闲置至少</span>
              <input
                v-model.lazy="idleText"
                class="input w-64 num"
                :class="{ 'is-invalid': !idleFilter.ok }"
                inputmode="numeric"
                placeholder="不限"
                aria-label="最小闲置时间"
              />
              <span class="select">
                <select v-model.number="idleUnit" class="input w-64" aria-label="闲置时间单位">
                  <option v-for="unit in IDLE_UNITS" :key="unit.value" :value="unit.value">{{ unit.label }}</option>
                </select>
                <span class="caret"><Icon name="chevron-down" :size="12" /></span>
              </span>
            </span>
            <!-- 不合法时不重读，说清表里实际是什么筛选 -->
            <span v-if="!idleFilter.ok" class="sg-idle-err" role="alert">
              {{ idleFilter.reason }}，表里仍是{{ minIdleMs === null ? '未按闲置筛选' : `闲置至少 ${formatDuration(minIdleMs)}` }}的结果
            </span>
            <span class="spacer" />
            <span class="muted num" style="font-size: var(--fs-11)">
              已加载 {{ formatCount(pendingRows.length) }}<template v-if="total !== null"> / 共 {{ formatCount(total) }}</template>
              <!-- 按闲置筛选时一次只扫有限的行数，没读完的话说出扫到了哪里 -->
              <template v-if="minIdleMs !== null && !pendingComplete && pendingNext !== null">
                ，已查到 <span class="sg-data">{{ pendingNext }}</span>
              </template>
            </span>
            <Btn
              v-if="!pendingComplete && !pendingFault"
              size="sm"
              :icon="pendingLoading ? 'loader' : 'chevron-down'"
              :disabled="pendingLoading"
              @click="loadMorePending"
            >
              {{ pendingLoading ? '加载中…' : '加载更多' }}
            </Btn>
          </div>

          <div v-if="pendingFault" class="emptyline">
            <Icon name="alert-circle" :size="16" />
            <span>待确认消息读取失败</span>
            <span class="stream-groups-error selectable">{{ pendingFault.text }}</span>
            <Btn size="sm" icon="refresh" @click="resetPending">重试</Btn>
          </div>
          <div v-else-if="pendingComplete && !pendingRows.length" class="emptyline">
            <Icon name="circle-check" :size="16" />
            <span>{{ filtered ? '没有符合筛选的待确认消息' : '没有待确认消息' }}</span>
          </div>
          <div v-else-if="pendingLoading && !pendingRows.length" class="emptyline">
            <Icon name="loader" :size="16" />
            <span>正在读取待确认消息…</span>
          </div>
          <!-- 按闲置筛选、满足条件的稀疏：这一次扫到上限还没找到。没读完，不能说「没有」 -->
          <div v-else-if="!pendingComplete && !pendingRows.length && pendingNext !== null" class="emptyline">
            <Icon name="search" :size="16" />
            <span>查到 <span class="sg-data">{{ pendingNext }}</span> 为止，还没有符合筛选的待确认消息</span>
            <Btn size="sm" icon="chevron-down" @click="loadMorePending">继续查找</Btn>
          </div>
          <!-- 勾选按 key-browser「多选」：复选框独占选择，这张表没有当前行 -->
          <VirtualTable
            v-else
            v-model:selected="checked"
            :rows="pendingRows"
            :columns="pendingColumns"
            :row-key="(row) => row.id"
            :selected-key="null"
            selectable
          >
            <template #id="{ row }"><span class="k">{{ row.id }}</span></template>
            <!-- 被 XNACK 释放的：持有者是空串、闲置是 -1，说状态而不是显示一个空名字和「0 毫秒」 -->
            <template #consumer="{ row }">
              <span v-if="isReleasedEntry(row) && textOf(row.consumer) === ''" class="sg-reading is-dim">无持有者（已释放）</span>
              <span v-else class="v">{{ textOf(row.consumer) }}</span>
            </template>
            <template #idle="{ row }">
              <span v-if="isReleasedEntry(row)" class="sg-reading is-dim" title="最后投递时间被置 0：任何认领都能立刻拿到它">
                可立即认领
              </span>
              <span v-else class="sg-reading num">{{ formatDuration(row.idleMs) }}</span>
            </template>
            <template #deliveries="{ row }">
              <!-- XNACK FATAL 的标记是 LLONG_MAX，到 JS 已经失真：说状态，不显示一个错的数字 -->
              <span v-if="isFatalDeliveries(row.deliveries)" class="sg-fatal" title="已被标记为永久失败（XNACK FATAL）">
                永久失败
              </span>
              <span v-else class="v num">{{ formatCount(row.deliveries) }}</span>
            </template>
          </VirtualTable>

          <!-- 同条目页的删除勾选：插在表格下方，不是浮层。只读会话下勾选照常可用，只有写按钮置灰 -->
          <div v-if="checked.size" class="dt-bulkbar">
            <span class="count">已选 <b>{{ formatCount(checked.size) }}</b> 条</span>
            <span class="scope">仅限已加载的 {{ formatCount(pendingRows.length) }} 条</span>
            <span class="spacer" />
            <Btn
              size="sm"
              :disabled="readonly || acking"
              :title="readonly ? '该连接为只读模式' : undefined"
              @click="openClaim"
            >
              认领给…
            </Btn>
            <span class="sg-gate" :title="readonly ? '该连接为只读模式' : (nackBlocked ?? undefined)">
              <Btn size="sm" :disabled="readonly || acking || !!nackBlocked" @click="openNack">释放…</Btn>
            </span>
            <!-- 入口是普通样式，危险色留给对话框里真正执行的按钮，同「释放…」 -->
            <span
              class="sg-gate"
              :title="readonly ? '该连接为只读模式' : (ackDeleteBlocked ?? '确认这些消息，并按策略删除 Stream 里的条目')"
            >
              <Btn size="sm" icon="trash" :disabled="readonly || acking || !!ackDeleteBlocked" @click="openAckDelete">
                确认并删除…
              </Btn>
            </span>
            <Btn
              size="sm"
              variant="dangerSolid"
              :icon="acking ? 'loader' : 'check'"
              :disabled="readonly || acking"
              :title="readonly ? '该连接为只读模式' : undefined"
              @click="ackChecked"
            >
              <span class="num">确认 {{ formatCount(checked.size) }} 条</span>
            </Btn>
            <Btn size="sm" variant="ghost" @click="checked = new Set()">取消选择</Btn>
          </div>
          <div v-if="checked.size && bulkBlockedNotes.length" class="blocked-notes">
            <span v-for="note in bulkBlockedNotes" :key="note">{{ note }}</span>
          </div>
        </template>
      </section>
    </template>

    <!-- Dlg 自带 Portal；放在详情的条件外，详情回到未选中时由各自的 failed / 成功回调关掉 -->
    <StreamClaimDialog
      v-if="claimTarget"
      :session-id="sessionId"
      :key-name="keyName"
      :group-name="claimTarget.group.name"
      :entries="claimTarget.entries"
      :consumers="consumers"
      :consumers-status="consumersState.status"
      @close="claimTarget = null"
      @claimed="onClaimed"
      @failed="onClaimFailed"
    />
    <StreamNackDialog
      v-if="nackTarget"
      :session-id="sessionId"
      :key-name="keyName"
      :group-name="nackTarget.group.name"
      :entries="nackTarget.entries"
      @close="nackTarget = null"
      @released="onNacked"
      @failed="onNackFailed"
    />
    <StreamAckDeleteDialog
      v-if="ackDeleteTarget"
      :session-id="sessionId"
      :key-name="keyName"
      :group-name="ackDeleteTarget.group.name"
      :entries="ackDeleteTarget.entries"
      :other-groups="ackDeleteTarget.otherGroups"
      @close="ackDeleteTarget = null"
      @done="onAckDeleted"
      @failed="onAckDeleteFailed"
    />
    <StreamAutoclaimDialog
      v-if="autoclaimTarget"
      :session-id="sessionId"
      :key-name="keyName"
      :group-name="autoclaimTarget.name"
      :consumers="consumers"
      :consumers-status="consumersState.status"
      @close="autoclaimTarget = null"
      @done="onAutoclaimed"
      @failed="onAutoclaimFailed"
    />
    <StreamGroupCreateDialog
      v-if="createOpen"
      :session-id="sessionId"
      :key-name="keyName"
      :groups="groups"
      @close="createOpen = false"
      @created="onCreated"
      @failed="onCreateFailed"
    />
    <StreamGroupSetIdDialog
      v-if="setIdTarget"
      :session-id="sessionId"
      :key-name="keyName"
      :group="setIdTarget"
      @close="setIdTarget = null"
      @done="onSetIdDone"
      @failed="onSetIdFailed"
    />
  </div>
</template>
