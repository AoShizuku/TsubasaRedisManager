<script setup lang="ts">
import type { KeyId } from '@/lib/redisKey'
import { computed, onMounted, ref } from 'vue'
import Btn from '@/components/ui/Btn.vue'
import VirtualTable, { type Column } from '@/components/ui/VirtualTable.vue'
import CollectionToolbar from './CollectionToolbar.vue'
import ValueDrawer from './ValueDrawer.vue'
import ValuePreview from './ValuePreview.vue'
import { useScanCollection } from './useScanCollection'
import { addSetMembers, deleteSetMembers, getSetMembers } from '@/api/redis'
import { base64FromText, base64Of, memberLocateBlockedReason, textOf } from '@/lib/redisText'
import { useSettingsStore } from '@/stores/settings'
import { useUiStore } from '@/stores/ui'
import { t } from '@/i18n'
import type { RedisText } from '@/types/ipc'

const props = defineProps<{ sessionId: string; keyName: KeyId; readonly: boolean }>()
const emit = defineEmits<{ changed: [] }>()

const settings = useSettingsStore()
const ui = useUiStore()
const collection = useScanCollection<RedisText>(async (cursor, pattern, count) => {
  const page = await getSetMembers(props.sessionId, props.keyName, cursor, pattern || null, count)
  return { items: page.members, cursor: page.cursor, completed: page.completed }
})

interface Row {
  member: string
  raw: RedisText
}

const rows = computed<Row[]>(() =>
  collection.items.value.map((raw) => ({ member: textOf(raw), raw })),
)

const columns = computed<Column[]>(() => [
  { key: 'member', label: t.viewer.member, grow: true },
  { key: 'actions', label: '', width: 40, align: 'right' },
])

const selected = ref<string | null>(null)
const selectedRow = computed(() => rows.value.find((row) => row.member === selected.value) ?? null)

onMounted(() => collection.reset())

async function addMember() {
  const result = await ui.prompt({
    title: t.viewer.addMember,
    fields: [{ name: 'member', label: t.viewer.member, multiline: true }],
  })
  if (!result?.member) return
  try {
    await addSetMembers(props.sessionId, props.keyName, [base64FromText(result.member)])
    await collection.reset()
    emit('changed')
  } catch (error) {
    ui.notifyError(error, t.viewer.addFailed)
  }
}

async function removeMember(row: Row) {
  const blocked = memberLocateBlockedReason(row.raw)
  if (blocked) {
    ui.notify('warn', blocked)
    return
  }
  if (settings.state.confirmDelete) {
    const ok = await ui.confirm({
      title: t.viewer.deleteMember,
      body: t.common.deleteIrreversible,
      detail: row.member,
      confirmText: t.common.delete,
      danger: true,
    })
    if (!ok) return
  }
  try {
    // 用原始字节删：成员可能不是 UTF-8，按显示出来的十六进制去删是删不掉的
    await deleteSetMembers(props.sessionId, props.keyName, [base64Of(row.raw)])
    if (selected.value === row.member) selected.value = null
    await collection.reset()
    emit('changed')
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
    :search-placeholder="t.viewer.set.searchPlaceholder"
    :add-label="t.viewer.addMember"
    @search="collection.reset($event)"
    @load-more="collection.loadMore()"
    @add="addMember"
  />

  <VirtualTable
    :rows="rows"
    :columns="columns"
    :row-key="(row) => row.member"
    :selected-key="selected"
    @row-click="selected = $event.member"
  >
    <template #member="{ row }">
      <ValuePreview :value="row.raw" />
    </template>
    <template #actions="{ row }">
      <span class="rowact">
        <Btn
          variant="ghost"
          size="sm"
          icon="trash"
          icon-only
          :disabled="readonly || memberLocateBlockedReason(row.raw) !== null"
          :title="memberLocateBlockedReason(row.raw) ?? t.common.delete"
          @click.stop="removeMember(row)"
        />
      </span>
    </template>
  </VirtualTable>

  <!--
    没有 target：集合成员既是值又是定位符，重取不了。这是 Redis 的数据模型而不是
    实现偷懒，所以不能只把按钮禁掉，得说出原因。见 doc/backend/ipc-contract.md「完整值重取」。
  -->
  <ValueDrawer
    :title="t.viewer.memberDetails"
    :value="selectedRow ? selectedRow.raw : null"
    :no-target-reason="t.viewer.memberNoTarget"
  />
</template>
