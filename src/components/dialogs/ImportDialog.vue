<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import Btn from '@/components/ui/Btn.vue'
import Dlg from '@/components/ui/Dlg.vue'
import Icon from '@/components/ui/Icon.vue'
import MarkedText from '@/components/ui/MarkedText.vue'
import Sw from '@/components/ui/Sw.vue'
import { pickOpenPath, type FileFilter } from '@/api/native'
import { startImportCommands, startImportKeys } from '@/api/redis'
import { transferToast, type ImportFormat } from '@/lib/transfer'
import { useSessionsStore } from '@/stores/sessions'
import { useTabsStore } from '@/stores/tabs'
import { useTasksStore } from '@/stores/tasks'
import { useUiStore } from '@/stores/ui'
import { t } from '@/i18n'

/**
 * 导入：「Key 备份」（导出生成的 CSV，逐行 RESTORE）或「命令文件」（每行一条命令，逐行执行）。
 *
 * **覆盖默认关。** 导入一份旧备份时默认覆盖，就是把线上新写的值静默换回旧的；
 * 缺省必须是不会丢数据的那一边（doc/backend/tasks.md「导入 Key」）。打开覆盖时后果写在按钮上，
 * 按钮变红 —— 被覆盖的原值没有撤销，与删除同一类（doc/frontend/batch.md「危险写在按钮上」）。
 *
 * 只读会话整个禁用并说明原因；后端在任务启动时与每一行写入时还会再拦。
 * 规则见 doc/frontend/import-export.md。
 */
const sessions = useSessionsStore()
const tabs = useTabsStore()
const tasks = useTasksStore()
const ui = useUiStore()

const target = computed(() => ui.importDialog)
const open = computed({
  get: () => !!target.value,
  set: (value: boolean) => {
    if (!value) ui.closeImport()
  },
})

const format = ref<ImportFormat>('keys')
const filePath = ref<string | null>(null)
const replace = ref(false)
const busy = ref(false)
const picking = ref(false)

/** 每次打开都从目标重置：覆盖开关尤其不能从上一次继承下来。 */
watch(target, (next) => {
  if (!next) return
  format.value = 'keys'
  filePath.value = null
  replace.value = false
  busy.value = false
  picking.value = false
})

const session = computed(() =>
  target.value ? sessions.sessions.get(target.value.sessionId) ?? null : null,
)
const scopeLabel = computed(() => (target.value ? tabs.scopeLabel(target.value.sessionId) : ''))
const readonly = computed(() => !!session.value?.readonly)

/** 覆盖只对 Key 备份有意义：命令文件里写什么就执行什么。 */
const overwriting = computed(() => format.value === 'keys' && replace.value)

const submitLabel = computed(() => {
  if (format.value === 'commands') return t.transfer.import.submitCommands
  return overwriting.value ? t.transfer.import.submitOverwrite : t.transfer.import.submit
})

const preview = computed(() => {
  if (format.value === 'commands') return t.transfer.import.commandsPreview
  return overwriting.value ? 'RESTORE <key> <ttl> <value> REPLACE' : 'RESTORE <key> <ttl> <value>'
})

const canSubmit = computed(() => !busy.value && !!session.value && !readonly.value && !!filePath.value)

/** 系统文件对话框的类型筛选。筛选名是文案，打开对话框时才取（doc/frontend/i18n.md「文案必须在渲染时取」）。 */
function filtersFor(kind: ImportFormat): FileFilter[] {
  const own =
    kind === 'keys'
      ? { name: t.transfer.filters.keyBackup, extensions: ['csv'] }
      : { name: t.transfer.filters.commandFile, extensions: ['txt', 'redis'] }
  return [own, { name: t.transfer.filters.allFiles, extensions: ['*'] }]
}

async function pickFile() {
  if (picking.value) return
  picking.value = true
  try {
    const picked = await pickOpenPath({
      title: format.value === 'keys' ? t.transfer.import.pickKeys : t.transfer.import.pickCommands,
      filters: filtersFor(format.value),
    })
    if (picked) filePath.value = picked
  } catch (error) {
    ui.notifyError(error, t.transfer.import.pickFailed)
  } finally {
    picking.value = false
  }
}

async function submit() {
  const current = target.value
  const path = filePath.value
  if (!current || !path || !canSubmit.value) return
  const kind = format.value === 'keys' ? 'importKeys' : 'importCommands'
  busy.value = true
  try {
    const started =
      format.value === 'keys'
        ? await startImportKeys(current.sessionId, { filePath: path, replace: replace.value })
        : await startImportCommands(current.sessionId, path)
    // 任务一启动就关对话框，进度归状态栏的任务条，结果归 toast（doc/frontend/batch.md「结果反馈」）
    ui.closeImport()
    void report(started.taskId, current.sessionId, kind)
  } catch (error) {
    ui.notifyError(error, t.transfer.import.failed)
  } finally {
    busy.value = false
  }
}

/**
 * 报结果，然后刷新读数。
 *
 * 导入改动的范围在读完文件之前谁也不知道，所以按「全库」处理：递增 keyspace 版本号，
 * 已打开的 key 标签页与 Key 浏览器重取，这个会话所有「前缀已扫到底」的承诺一并作废
 * （`invalidateKeyspace`）。三种结局都刷 —— 停下或失败之前恢复的 key 已经在库里了。
 * 只刷读数，不动标签状态，理由同批量操作（doc/frontend/batch.md「结果反馈」）。
 * 树不跟着版本号刷新，新导入的 key 要「重新扫描」才出现，toast 里说明。
 */
async function report(taskId: string, sessionId: string, kind: 'importKeys' | 'importCommands') {
  const summary = await tasks.watchSettled(taskId)
  const toast = transferToast(kind, summary)
  ui.notify(toast.kind, toast.text, toast.detail)
  sessions.invalidateKeyspace(sessionId)
}
</script>

<template>
  <Dlg
    v-if="target"
    v-model:open="open"
    :title="t.transfer.import.title"
    :description="scopeLabel"
    :width="520"
    :busy="busy"
  >
    <div class="form">
      <!-- 只读整个禁用，说明原因，而不是让用户选完文件点下去才被后端拒 -->
      <div v-if="readonly" class="banner banner-warn" style="margin-bottom: 14px">
        <Icon name="lock" :size="12" />
        <span>{{ t.transfer.import.readonlyBanner }}</span>
      </div>

      <div class="form-sec">
        <div class="cap">{{ t.transfer.import.format }}</div>

        <label class="pop-opt">
          <span class="radio" :class="{ on: format === 'keys' }" @click="format = 'keys'" />
          <span>{{ t.transfer.import.keys }}</span>
        </label>
        <p class="transfer-opt-hint">{{ t.transfer.import.keysHint }}</p>

        <label class="pop-opt">
          <span class="radio" :class="{ on: format === 'commands' }" @click="format = 'commands'" />
          <span>{{ t.transfer.import.commands }}</span>
        </label>
        <p class="transfer-opt-hint">
          <MarkedText :text="t.transfer.import.commandsHint" code-tag="span" code-class="mono" />
        </p>
      </div>

      <div class="form-sec">
        <div class="cap">{{ t.transfer.import.file }}</div>
        <div class="transfer-file">
          <span v-if="filePath" class="transfer-path" :title="filePath">{{ filePath }}</span>
          <span v-else class="transfer-path is-unset">{{ t.transfer.file.unset }}</span>
          <Btn size="sm" icon="folder-open" :disabled="picking || readonly" @click="pickFile">
            {{ filePath ? t.transfer.file.change : t.transfer.file.choose }}
          </Btn>
        </div>
      </div>

      <div v-if="format === 'keys'" class="form-sec">
        <div class="cap">{{ t.transfer.import.existing }}</div>
        <label class="transfer-replace">
          <Sw v-model="replace" :disabled="readonly" />
          <span>{{ t.transfer.import.replace }}</span>
        </label>
        <p class="field-hint" style="grid-column: auto; margin-top: 6px">
          <template v-if="replace">{{ t.transfer.import.replaceOn }}</template>
          <template v-else>{{ t.transfer.import.replaceOff }}</template>
        </p>
      </div>
    </div>

    <template #footer>
      <div class="bulk-note">
        <span v-if="overwriting" class="bulk-danger">
          <Icon name="alert-triangle" :size="12" />
          {{ t.transfer.import.noteOverwrite }}
        </span>
        <span v-else-if="format === 'keys'">{{ t.transfer.import.noteKeys }}</span>
        <span v-else>{{ t.transfer.import.noteCommands }}</span>
        <span class="bulk-cmd mono">{{ preview }}</span>
      </div>

      <span class="spacer" />
      <Btn :disabled="busy" @click="ui.closeImport()">{{ t.common.cancel }}</Btn>
      <Btn
        :variant="overwriting ? 'dangerSolid' : 'primary'"
        icon="upload"
        :disabled="!canSubmit"
        :title="readonly ? t.common.readonlyConnection : undefined"
        @click="submit"
      >
        {{ submitLabel }}
      </Btn>
    </template>
  </Dlg>
</template>
