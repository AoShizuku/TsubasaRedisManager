<script setup lang="ts">
import { computed, ref, shallowRef, triggerRef, watch } from 'vue'
import Btn from '@/components/ui/Btn.vue'
import Icon from '@/components/ui/Icon.vue'
import Seg from '@/components/ui/Seg.vue'
import VirtualTable, { type Column } from '@/components/ui/VirtualTable.vue'
import { toFault, type AppFault } from '@/api/invoke'
import { getStreamConsumers, getStreamPending, getStreamPendingSummary } from '@/api/redis'
import { capabilityBlockedReason } from '@/lib/capabilities'
import { formatCount, formatDuration } from '@/lib/format'
import { base64Of, textOf } from '@/lib/redisText'
import {
  formatInactive,
  IDLE_UNITS,
  isFatalDeliveries,
  parseIdleFilter,
  PENDING_PAGE,
  pendingTotal,
  STREAM_KEY_MISSING,
  STREAM_NO_GROUP,
  type GroupsState,
} from '@/lib/streamGroups'
import { useSessionsStore } from '@/stores/sessions'
import { useUiStore } from '@/stores/ui'
import type { StreamConsumer, StreamPendingEntry, StreamPendingSummary } from '@/types/ipc'

/**
 * Stream 的消费组页：组表 + 选中组的详情（消费者、待确认消息）。
 * 见 doc/frontend/stream-viewer.md「消费组页」。
 *
 * 组表的状态归 StreamViewer：条目页删除与裁剪前要重读它来写警告。这里只读 `groupsState`，
 * 刷新时调 `reloadGroups`；选中的组与详情是这一页自己的。
 */
const props = defineProps<{
  sessionId: string
  keyName: string
  groupsState: GroupsState
  /** StreamViewer 的 `loadGroups`：返回这一次读到的结论，不切回 loading。 */
  reloadGroups: () => Promise<GroupsState>
}>()

const sessions = useSessionsStore()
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
]

const pendingColumns: Column[] = [
  { key: 'id', label: 'ID', width: 200 },
  { key: 'consumer', label: '持有者', grow: true },
  { key: 'idle', label: '闲置', width: 130, align: 'right', title: '距这条消息上次被投递' },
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
    if (!(await handleGone(fault))) consumersState.value = { status: 'error', fault }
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
    if (!(await handleGone(fault))) summaryState.value = { status: 'error', fault }
  }
}

/* ── 详情：待确认消息（PEL 明细）─────────────────────── */

/** 持有者筛选：`base64Of(consumer.name)`，`''` = 全部。 */
const holder = ref('')
/** 正在筛的消费者的显示名。消费者列表刷新后它可能不在了，仍要说得出筛的是谁。 */
const holderLabel = ref('')
const idleText = ref('')
const idleUnit = ref<number>(IDLE_UNITS[0].value)

const idleBlocked = computed(() =>
  capabilityBlockedReason(sessions.sessions.get(props.sessionId)?.capabilities, 'xpendingIdle'),
)
const idleFilter = computed(() => parseIdleFilter(idleText.value, idleUnit.value))
/** 生效的最小闲置时间。不可用时不带：能力在运行时降级后，已填的值不能再发出去。 */
const minIdleMs = computed(() => (idleBlocked.value || !idleFilter.value.ok ? null : idleFilter.value.ms))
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
 * 续页 push 后 `triggerRef`。
 */
const pendingRows = shallowRef<StreamPendingEntry[]>([])
const pendingComplete = ref(false)
const pendingLoading = ref(false)
/** 第一页就读失败时在表的位置写出来；续页失败只发通知，已加载的行留着。 */
const pendingFault = shallowRef<AppFault | null>(null)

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
    // 与条目分页同一个语义：续页从上一批最后一个 ID 开排他，`(` 由后端换成相邻 ID（5.x / 6.0 不认 `(`）
    const last = pendingRows.value[pendingRows.value.length - 1]?.id
    const page = await getStreamPending(props.sessionId, props.keyName, group, {
      start: last ? `(${last}` : '-',
      end: '+',
      count: PENDING_PAGE,
      consumerBase64: holderBase64.value,
      minIdleMs: minIdleMs.value,
    })
    if (mine !== pendingEpoch) return
    pendingRows.value.push(...page)
    triggerRef(pendingRows)
    pendingComplete.value = page.length < PENDING_PAGE
  } catch (error) {
    if (mine !== pendingEpoch) return
    const fault = toFault(error)
    if (await handleGone(fault)) return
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
  pendingComplete.value = false
  pendingLoading.value = false
  pendingFault.value = null
  holder.value = ''
  holderLabel.value = ''
}

/**
 * 读详情时发现对象不在了：组被别处删掉（`stream_no_group`），或 key 被删掉（`stream_key_missing`；
 * `XPENDING` 对不存在的 key 回的也是 `stream_no_group`）。回到未选中并重读组表 ——
 * key 真的没了时，StreamViewer 从组表的读取结论里认出来，交给 KeyTab 切到失效态，这里不再多报一条。
 */
async function handleGone(fault: AppFault): Promise<boolean> {
  if (fault.code !== STREAM_NO_GROUP && fault.code !== STREAM_KEY_MISSING) return false
  const name = selectedGroup.value ? textOf(selectedGroup.value.name) : ''
  clearSelection()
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

/** 选中时组表的高度：表头 30px + 底边 1px + 行，行高与 VirtualTable 同用 `--h-row`。 */
const cappedGroupsHeight = computed(
  () => `calc(31px + ${Math.min(groups.value.length, CAPPED_GROUP_ROWS)} * var(--h-row))`,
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
          <Btn size="sm" variant="ghost" icon="x" icon-only title="收起详情" @click="clearSelection" />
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
            <!-- 能力不可用时置灰，原因原样用后端的 reason；title 挂在外层，禁用的控件收不到悬停 -->
            <span class="sg-idle" :title="idleBlocked ?? (idleFilter.ok ? undefined : idleFilter.reason)">
              <span class="sg-label" :class="{ 'is-dim': !!idleBlocked }">闲置至少</span>
              <input
                v-model.lazy="idleText"
                class="input w-64 num"
                :class="{ 'is-invalid': !idleBlocked && !idleFilter.ok }"
                inputmode="numeric"
                placeholder="不限"
                aria-label="最小闲置时间"
                :disabled="!!idleBlocked"
              />
              <span class="select">
                <select v-model.number="idleUnit" class="input w-64" aria-label="闲置时间单位" :disabled="!!idleBlocked">
                  <option v-for="unit in IDLE_UNITS" :key="unit.value" :value="unit.value">{{ unit.label }}</option>
                </select>
                <span class="caret"><Icon name="chevron-down" :size="12" /></span>
              </span>
            </span>
            <span v-if="idleBlocked" class="sg-blocked">{{ idleBlocked }}</span>
            <span class="spacer" />
            <span class="muted num" style="font-size: var(--fs-11)">
              已加载 {{ formatCount(pendingRows.length) }}<template v-if="total !== null"> / 共 {{ formatCount(total) }}</template>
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
          <!-- rowKey 是 ID：下一段的勾选（确认 / 认领 / 释放）按 key-browser「多选」那套接在这张表上，
               勾选集合与当前行是两套状态。这一段没有写操作，所以还没有复选框列 -->
          <VirtualTable
            v-else
            :rows="pendingRows"
            :columns="pendingColumns"
            :row-key="(row) => row.id"
            :selected-key="null"
          >
            <template #id="{ row }"><span class="k">{{ row.id }}</span></template>
            <template #consumer="{ row }"><span class="v">{{ textOf(row.consumer) }}</span></template>
            <template #idle="{ row }"><span class="sg-reading num">{{ formatDuration(row.idleMs) }}</span></template>
            <template #deliveries="{ row }">
              <!-- XNACK FATAL 的标记是 LLONG_MAX，到 JS 已经失真：说状态，不显示一个错的数字 -->
              <span v-if="isFatalDeliveries(row.deliveries)" class="sg-fatal" title="已被标记为永久失败（XNACK FATAL）">
                永久失败
              </span>
              <span v-else class="v num">{{ formatCount(row.deliveries) }}</span>
            </template>
          </VirtualTable>
        </template>
      </section>
    </template>
  </div>
</template>
