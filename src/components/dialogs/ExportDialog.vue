<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import Btn from '@/components/ui/Btn.vue'
import Dlg from '@/components/ui/Dlg.vue'
import KeyScopePicker from './KeyScopePicker.vue'
import { pickSavePath } from '@/api/native'
import { startExportKeys } from '@/api/redis'
import { scopeAffected, scopeReady, scopeTaskArgs, type KeyScope } from '@/lib/keyScope'
import { exportFileName, transferToast } from '@/lib/transfer'
import { useSessionsStore } from '@/stores/sessions'
import { useSettingsStore } from '@/stores/settings'
import { useTabsStore } from '@/stores/tabs'
import { useTasksStore } from '@/stores/tasks'
import { useUiStore } from '@/stores/ui'
import { t } from '@/i18n'

/**
 * 导出 Key：把作用范围里每个 key 的 DUMP 与剩余 TTL 写成 CSV，「导入」可以原样恢复。
 *
 * 作用范围与批量对话框同一个组件，但**不试算**：导出是读操作，数错了没有任何后果，
 * 犯不着为一个数字把 SCAN 跑两遍。模式下就老实写「数量未知」。
 * 只读会话照常可用 —— 只读拦的是写，导出不写库。规则见 doc/frontend/import-export.md。
 */
const sessions = useSessionsStore()
const settings = useSettingsStore()
const tabs = useTabsStore()
const tasks = useTasksStore()
const ui = useUiStore()

const target = computed(() => ui.exportDialog)
const open = computed({
  get: () => !!target.value,
  set: (value: boolean) => {
    if (!value) ui.closeExport()
  },
})

const scope = ref<KeyScope>('pattern')
const pattern = ref('')
const outputPath = ref<string | null>(null)
const busy = ref(false)
const picking = ref(false)

/** 每次打开都从目标重置，避免残留上一次的输入（包括上一次选的文件）。 */
watch(target, (next) => {
  if (!next) return
  scope.value = next.scope
  pattern.value = next.pattern
  outputPath.value = null
  busy.value = false
  picking.value = false
})

const session = computed(() =>
  target.value ? sessions.sessions.get(target.value.sessionId) ?? null : null,
)
const scopeLabel = computed(() => (target.value ? tabs.scopeLabel(target.value.sessionId) : ''))

const selectedCount = computed(() => target.value?.keys.length ?? 0)
/** 导出不试算，模式下永远是 null —— 不要编数字。 */
const affected = computed(() => scopeAffected(scope.value, selectedCount.value, null))

const submitLabel = computed(() =>
  affected.value === null ? t.transfer.export.submit : t.transfer.export.submitCount(affected.value),
)

const preview = computed(() =>
  scope.value === 'keys'
    ? 'DUMP <key> + PTTL <key>'
    : `SCAN MATCH ${pattern.value.trim() || t.transfer.export.patternPlaceholder} → DUMP + PTTL`,
)

const canSubmit = computed(
  () =>
    !busy.value &&
    !!session.value &&
    !!outputPath.value &&
    scopeReady(scope.value, selectedCount.value, pattern.value),
)

/** 系统「另存为」。默认文件名带连接名、db 与时间，覆盖已有文件由系统对话框自己确认。 */
async function pickOutput() {
  const current = session.value
  if (!current || picking.value) return
  picking.value = true
  try {
    const picked = await pickSavePath({
      title: t.transfer.export.title,
      defaultPath:
        outputPath.value ??
        exportFileName(current.name, current.cluster ? null : current.db, new Date()),
      filters: [{ name: t.transfer.filters.keyBackup, extensions: ['csv'] }],
    })
    if (picked) outputPath.value = picked
  } catch (error) {
    ui.notifyError(error, t.transfer.export.pickFailed)
  } finally {
    picking.value = false
  }
}

async function submit() {
  const current = target.value
  const path = outputPath.value
  if (!current || !path || !canSubmit.value) return
  busy.value = true
  try {
    const started = await startExportKeys(current.sessionId, {
      ...scopeTaskArgs(scope.value, current.keys, pattern.value),
      outputPath: path,
      count: settings.state.scanCount,
    })
    // 任务一启动就关对话框，进度归状态栏的任务条，结果归 toast（doc/frontend/batch.md「结果反馈」）
    ui.closeExport()
    void report(started.taskId)
  } catch (error) {
    ui.notifyError(error, t.transfer.toast.failed.export)
  } finally {
    busy.value = false
  }
}

/**
 * 报结果。**已跳过要说出来**：导出的数字就是文件里的行数，勾了 100 个只写了 87 行，
 * 不说就是「漏了 13 个」（doc/backend/tasks.md「导出与导入：已跳过是第三态」）。
 * 导出不改数据，不刷新任何读数。
 */
async function report(taskId: string) {
  const summary = await tasks.watchSettled(taskId)
  const toast = transferToast('export', summary)
  ui.notify(toast.kind, toast.text, toast.detail)
}
</script>

<template>
  <Dlg
    v-if="target"
    v-model:open="open"
    :title="t.transfer.export.title"
    :description="scopeLabel"
    :width="520"
    :busy="busy"
  >
    <div class="form">
      <KeyScopePicker
        v-model:scope="scope"
        v-model:pattern="pattern"
        :selected-count="selectedCount"
      />

      <div class="form-sec">
        <div class="cap">{{ t.transfer.export.saveTo }}</div>
        <div class="transfer-file">
          <span v-if="outputPath" class="transfer-path" :title="outputPath">{{ outputPath }}</span>
          <span v-else class="transfer-path is-unset">{{ t.transfer.file.unset }}</span>
          <Btn size="sm" icon="folder-open" :disabled="picking" @click="pickOutput">
            {{ outputPath ? t.transfer.file.change : t.transfer.file.choose }}
          </Btn>
        </div>
      </div>
    </div>

    <template #footer>
      <div class="bulk-note">
        <span>{{ t.transfer.export.note }}</span>
        <span class="bulk-cmd mono">{{ preview }}</span>
      </div>

      <span class="spacer" />
      <Btn :disabled="busy" @click="ui.closeExport()">{{ t.common.cancel }}</Btn>
      <Btn variant="primary" icon="download" :disabled="!canSubmit" @click="submit">
        <span class="num">{{ submitLabel }}</span>
      </Btn>
    </template>
  </Dlg>
</template>
