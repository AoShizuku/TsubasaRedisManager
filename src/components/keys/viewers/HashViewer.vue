<script setup lang="ts">
import { keyIdBase64, type KeyId } from '@/lib/redisKey'
import { computed, onMounted, ref } from 'vue'
import Btn from '@/components/ui/Btn.vue'
import VirtualTable, { type Column } from '@/components/ui/VirtualTable.vue'
import HashFieldAddDialog from '@/components/dialogs/HashFieldAddDialog.vue'
import HashFieldTtlDialog from '@/components/dialogs/HashFieldTtlDialog.vue'
import MarkedText from '@/components/ui/MarkedText.vue'
import CollectionToolbar from './CollectionToolbar.vue'
import HashFieldTtlCell from './HashFieldTtlCell.vue'
import ValueDrawer from './ValueDrawer.vue'
import ValuePreview from './ValuePreview.vue'
import { useScanCollection } from './useScanCollection'
import { deleteHashFields, getHashEntries, renameHashField, setHashField } from '@/api/redis'
import {
  countdownDeadline,
  fieldTtlRemaining,
  fieldTtlView,
  summarizeFieldTtlOutcomes,
  useCountdownClock,
} from '@/lib/hashFieldTtl'
import type { TtlMode } from '@/lib/ttl'
import {
  base64FromText,
  base64Of,
  isBinaryText,
  textEditBlockedReason,
  textOf,
} from '@/lib/redisText'
import { useSessionsStore } from '@/stores/sessions'
import { useSettingsStore } from '@/stores/settings'
import { useUiStore } from '@/stores/ui'
import { t } from '@/i18n'
import type { HashEntry, HashFieldTtlOutcome, ValueRef } from '@/types/ipc'

const props = defineProps<{ sessionId: string; keyName: KeyId; readonly: boolean }>()
const emit = defineEmits<{ changed: [] }>()

const sessions = useSessionsStore()
const settings = useSettingsStore()
const ui = useUiStore()

/** 一行数据连同它所在那一页到达的时刻（`performance.now()`），字段 TTL 的本地倒计时从这里起算。 */
interface Loaded {
  entry: HashEntry
  at: number
}

const collection = useScanCollection<Loaded>(async (cursor, pattern, count) => {
  const page = await getHashEntries(props.sessionId, props.keyName, cursor, pattern || null, count)
  const at = performance.now()
  return {
    items: page.entries.map((entry) => ({ entry, at })),
    cursor: page.cursor,
    completed: page.completed,
  }
})

interface Row {
  /**
   * 行标识 = 字段名的原始字节（base64）。勾选、当前行、表格 rowKey 都认它，不认展示文本：
   * 非 UTF-8 的 `0xff` 显示成 `ff`，和 UTF-8 的字段 `ff` 撞名，勾一行会两行都勾上，批量写改到没选的字段。
   */
  id: string
  /** 展示用（`textOf`），只用于显示与编辑框 */
  field: string
  entry: HashEntry
  at: number
}

/* RESP2 的扁平数组与 RESP3 的 map 差异已经在后端吃掉了，这里拿到的就是字段对 */
const rows = computed<Row[]>(() =>
  collection.items.value.map(({ entry, at }) => ({
    id: base64Of(entry.field),
    field: textOf(entry.field),
    entry,
    at,
  })),
)

/* ── 字段 TTL（能力 hashFieldTtl）────────────────────────
   全部只在能力可用时出现；不可用时这张表与没有这个功能时完全一样，不置灰占位。
   见 doc/frontend/ttl.md「Hash 字段 TTL」。 */

const fieldTtlUsable = computed(
  () => sessions.sessions.get(props.sessionId)?.capabilities.hashFieldTtl?.usable === true,
)
/** 批量勾选：只读会话下没有可做的批量操作，复选框整列不出现 */
const fieldTtlBatch = computed(() => fieldTtlUsable.value && !props.readonly)

const columns = computed<Column[]>(() => [
  { key: 'field', label: t.viewer.field, width: 260 },
  { key: 'value', label: t.viewer.value, grow: true },
  ...(fieldTtlUsable.value
    ? [{ key: 'ttl', label: t.viewer.hash.ttlColumn, width: 96, align: 'right' as const }]
    : []),
  { key: 'actions', label: '', width: 68, align: 'right' },
])

/* 整个查看器一个 1 秒 tick，只在还有字段在倒数时运行；每行渲染时按到达时刻现算 */
const deadline = computed(() =>
  fieldTtlUsable.value
    ? countdownDeadline(collection.items.value.map(({ entry, at }) => ({ ttl: entry.ttl, at })))
    : null,
)
const now = useCountdownClock(deadline)

function remainingOf(row: Row): number | null {
  return fieldTtlRemaining(row.entry.ttl, row.at, now.value)
}

/** 勾中的行（`Row.id`）。重新加载时清空 —— 表换了一批，旧的勾选没有对应的行了。 */
const checked = ref(new Set<string>())
const ttlDialogOpen = ref(false)
/** 按原始字节去重：HSCAN 跨页可能把同一个字段返回两次 */
const checkedFields = computed(() => {
  const picked = new Map<string, { label: string; base64: string }>()
  for (const row of rows.value) {
    if (checked.value.has(row.id) && !picked.has(row.id)) picked.set(row.id, { label: row.field, base64: row.id })
  }
  return [...picked.values()]
})

/** 所有重新取第一页的地方都走这里，勾选随之清空；「加载更多」不清，那是同一批的延续。 */
function reload(pattern?: string) {
  checked.value = new Set()
  return collection.reset(pattern)
}

/** 写成功之后：重取并通知 KeyTab（转正、刷新元信息、重挂视图）。 */
async function afterWrite() {
  await reload()
  emit('changed')
}

function onFieldTtlApplied(outcomes: HashFieldTtlOutcome[], mode: TtlMode) {
  ttlDialogOpen.value = false
  const notice = summarizeFieldTtlOutcomes(outcomes, mode)
  ui.notify(notice.kind, notice.text, notice.detail)
  void afterWrite()
}

/**
 * 批量中途失败：后端每 1000 个字段一块，失败之前的块已经生效 —— 照样刷新，并把这件事说出来。
 * 刷新走 afterWrite：改了一部分也是对这个 key 动过手。
 */
function onFieldTtlFailed(cause: unknown) {
  ttlDialogOpen.value = false
  ui.notifyError(cause, t.viewer.hash.fieldTtlFailed)
  void afterWrite()
}

const selected = ref<string | null>(null)
const selectedRow = computed(() => rows.value.find((row) => row.id === selected.value) ?? null)

/**
 * 分页里的字段值按 64 KiB 截断（`MEMBER_VALUE_LIMIT`），抽屉靠这个定位符重取完整值。
 *
 * 字段名走 `base64Of` 而不是 `base64FromText(row.field)`：`row.field` 是
 * `textOf()` 的产物，字段名不是 UTF-8 时它是一串十六进制，拿去 HGET 取不到东西。
 */
const drawerTarget = computed<ValueRef | null>(() =>
  selectedRow.value
    ? {
        kind: 'hashField',
        keyBase64: keyIdBase64(props.keyName),
        fieldBase64: base64Of(selectedRow.value.entry.field),
      }
    : null,
)

/** 抽屉标题带上该字段的过期读数（随共享 tick 走），能力不可用或没取到时与原来一样 */
const drawerTitle = computed(() => {
  const row = selectedRow.value
  if (!row) return t.viewer.valueDetails
  const remaining = fieldTtlUsable.value ? remainingOf(row) : null
  if (remaining === null) return t.viewer.hash.drawerTitle(row.field)
  const view = fieldTtlView(remaining, settings.state.ttlSoonThreshold)
  return view.state === 'live' || view.state === 'soon'
    ? t.viewer.hash.drawerTitleRemaining(row.field, view.text)
    : t.viewer.hash.drawerTitleTtl(row.field, view.text)
})

onMounted(() => reload())

/**
 * 这一行能不能走文本编辑框，不能的话原因是什么。字段名也要查：它同样是
 * `textOf()` 的产物，非 UTF-8 时照着存回去会建出一个名叫 `1f 8b 08` 的字段。
 */
function uneditableReason(row: Row): string | null {
  const blocked = textEditBlockedReason(row.entry.value)
  if (blocked) return blocked
  if (isBinaryText(row.entry.field)) return t.viewer.hash.binaryFieldName
  return null
}

async function editField(row: Row) {
  const blocked = uneditableReason(row)
  if (blocked) {
    ui.notify('warn', blocked, t.viewer.hash.editHint)
    return
  }
  const result = await ui.prompt({
    title: t.viewer.hash.edit,
    fields: [
      { name: 'field', label: t.viewer.field, value: row.field, mono: true },
      { name: 'value', label: t.viewer.value, value: textOf(row.entry.value), multiline: true },
    ],
    // 后端按能力保留字段 TTL（doc/backend/capabilities.md「Hash 保存」），这里只是把这件事说出来
    note: fieldTtlUsable.value ? t.viewer.hash.keepTtlNote : null,
  })
  if (!result) return
  const renamed = result.field !== row.field
  try {
    if (renamed) {
      // 一个命令完成删旧写新，新字段继承旧字段的过期时间
      await renameHashField(
        props.sessionId,
        props.keyName,
        base64Of(row.entry.field),
        base64FromText(result.field),
        base64FromText(result.value),
      )
    } else {
      // 送回原始字节。`row.field` 是 `textOf()` 的产物，拿它当字段名
      // 会 HSET 出**另一个**字段而不是更新这一个。
      await setHashField(
        props.sessionId,
        props.keyName,
        base64Of(row.entry.field),
        base64FromText(result.value),
      )
    }
    await afterWrite()
    ui.notify('ok', t.common.saved)
  } catch (error) {
    ui.notifyError(error, t.common.saveFailed)
  }
}

const addOpen = ref(false)

async function addField() {
  // 能设过期时间的服务端上走带 TTL 区块的对话框；否则保持原来的简单输入框
  if (fieldTtlUsable.value) {
    addOpen.value = true
    return
  }
  const result = await ui.prompt({
    title: t.viewer.hash.add,
    fields: [
      { name: 'field', label: t.viewer.field, mono: true },
      { name: 'value', label: t.viewer.value, multiline: true },
    ],
  })
  if (!result?.field) return
  try {
    await setHashField(
      props.sessionId,
      props.keyName,
      base64FromText(result.field),
      base64FromText(result.value),
    )
    await afterWrite()
  } catch (error) {
    ui.notifyError(error, t.viewer.addFailed)
  }
}

async function removeField(row: Row) {
  if (settings.state.confirmDelete) {
    const ok = await ui.confirm({
      title: t.viewer.hash.deleteTitle,
      body: t.common.deleteIrreversible,
      detail: row.field,
      confirmText: t.common.delete,
      danger: true,
    })
    if (!ok) return
  }
  try {
    // 原始字节，不是界面上那串十六进制 —— 后者 HDEL 谁也删不掉
    await deleteHashFields(props.sessionId, props.keyName, [base64Of(row.entry.field)])
    if (selected.value === row.id) selected.value = null
    await afterWrite()
  } catch (error) {
    ui.notifyError(error, t.common.deleteFailed)
  }
}
</script>

<template>
  <CollectionToolbar
    :loaded="rows.length"
    :complete="collection.complete.value"
    :loading="collection.loading.value"
    :readonly="readonly"
    :search-placeholder="t.viewer.hash.searchPlaceholder"
    :add-label="t.viewer.hash.add"
    @search="reload($event)"
    @load-more="collection.loadMore()"
    @add="addField"
  />

  <VirtualTable
    v-model:selected="checked"
    :rows="rows"
    :columns="columns"
    :row-key="(row) => row.id"
    :selected-key="selected"
    :selectable="fieldTtlBatch"
    @row-click="selected = $event.id"
  >
    <template #field="{ row }">
      <span class="k">{{ row.field }}</span>
    </template>
    <template #value="{ row }">
      <ValuePreview :value="row.entry.value" />
    </template>
    <template #ttl="{ row }">
      <HashFieldTtlCell
        :session-id="sessionId"
        :key-name="keyName"
        :field="row.field"
        :field-base64="row.id"
        :remaining="remainingOf(row)"
        :readonly="readonly"
        @changed="afterWrite"
      />
    </template>
    <template #actions="{ row }">
      <span class="rowact">
        <!-- 不能编辑的行直接禁用并写明原因，不要等用户点下去才报错 -->
        <Btn
          variant="ghost"
          size="sm"
          icon="pencil"
          icon-only
          :disabled="readonly || uneditableReason(row) !== null"
          :title="uneditableReason(row) ?? t.common.edit"
          @click.stop="editField(row)"
        />
        <Btn
          variant="ghost"
          size="sm"
          icon="trash"
          icon-only
          :disabled="readonly"
          :title="t.common.delete"
          @click.stop="removeField(row)"
        />
      </span>
    </template>
  </VirtualTable>

  <!-- 插在表格与抽屉之间，不是浮层（与 Key 浏览器、Stream 同一个操作条） -->
  <div v-if="fieldTtlBatch && checked.size" class="dt-bulkbar">
    <span class="count"><MarkedText :text="t.viewer.hash.selected(checkedFields.length)" /></span>
    <!-- 勾的只可能是已加载的行 -->
    <span class="scope">{{ t.viewer.hash.loadedOnly(rows.length) }}</span>
    <span class="spacer" />
    <Btn size="sm" icon="clock" @click="ttlDialogOpen = true">{{ t.viewer.hash.setTtl }}</Btn>
    <Btn size="sm" variant="ghost" @click="checked = new Set()">{{ t.common.clearSelection }}</Btn>
  </div>

  <ValueDrawer
    :title="drawerTitle"
    :value="selectedRow ? selectedRow.entry.value : null"
    :session-id="sessionId"
    :target="drawerTarget"
  />

  <!-- Dlg 自带 Portal，放在哪儿都浮在最上层 -->
  <HashFieldTtlDialog
    v-if="ttlDialogOpen"
    :session-id="sessionId"
    :key-name="keyName"
    :fields="checkedFields"
    @close="ttlDialogOpen = false"
    @applied="onFieldTtlApplied"
    @failed="onFieldTtlFailed"
  />
  <HashFieldAddDialog
    v-if="addOpen"
    :session-id="sessionId"
    :key-name="keyName"
    @close="addOpen = false"
    @added="addOpen = false; afterWrite()"
  />
</template>
