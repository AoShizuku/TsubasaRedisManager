<script setup lang="ts">
import { computed } from 'vue'
import Btn from '@/components/ui/Btn.vue'
import Icon from '@/components/ui/Icon.vue'
import JsonTextEditor from './JsonTextEditor.vue'
import { capabilityBlockedReason } from '@/lib/capabilities'
import { formatBytes } from '@/lib/format'
import { utf8Length } from '@/lib/jsonText'
import { useSessionsStore } from '@/stores/sessions'
import { useUiStore } from '@/stores/ui'
import { t } from '@/i18n'
import type { JsonTextDoc } from './useJsonTextDoc'

/**
 * 文本视图：整份文档（根节点）的 JSON 文本，可以整份写回。文本与草稿在 `useJsonTextDoc`（由 `JsonViewer` 持有，
 * 切到树视图再回来草稿还在）。见 doc/frontend/json-viewer.md「文本视图」。
 */
const props = defineProps<{ doc: JsonTextDoc; sessionId: string; readonly: boolean }>()
const emit = defineEmits<{
  /** 整份写回成功（已经读回服务端此刻的文本） */
  saved: []
  /** 文本超过上限：去树里看 */
  openTree: []
}>()

defineSlots<{
  /** 工具条最左边：「文本 / 树」切换 */
  lead?: () => unknown
}>()

const sessions = useSessionsStore()
const ui = useUiStore()

const status = computed(() => props.doc.status.value)
const ready = computed(() => status.value.status === 'ready')

/**
 * 整份写回根路径走脚本才能保留过期时间（valkey-json 与 Dragonfly 的根路径写会清掉 TTL），
 * 脚本不可用就不能写，同 STRING 保存的口径。树上按节点写不受影响。原因写在工具条下面。
 */
const scriptingBlocked = computed(() =>
  capabilityBlockedReason(sessions.sessions.get(props.sessionId)?.capabilities, 'scripting'),
)

/** 不能改：只读会话，或原文含非 UTF-8（显示的不是原来的字节） */
const locked = computed(() => props.readonly || props.doc.binary.value)
/** 编辑器只读：不能改，或者正在保存 / 正在读（`busy`） */
const editorReadonly = computed(() => locked.value || props.doc.busy.value)

const saveDisabled = computed(
  () => locked.value || scriptingBlocked.value !== null || props.doc.busy.value || !props.doc.dirty.value,
)

const saveTitle = computed(() => {
  if (props.readonly) return t.common.readonlyConnection
  if (scriptingBlocked.value) return scriptingBlocked.value
  if (props.doc.binary.value) return t.json.text.binaryTitle
  return t.json.text.saveRootTitle
})

/** 编辑器里这份文本的 UTF-8 字节数（排过版的会比服务端存的紧凑形式大） */
const byteLength = computed(() => utf8Length(props.doc.text.value))

async function save() {
  if (!(await props.doc.save())) return
  ui.notify('ok', t.common.saved)
  emit('saved')
  // 没有新的改动就读回服务端此刻存的样子（大整数、-0.0 这类值存进去未必还是你写的那份文本）
  await props.doc.settleAfterSave()
}

async function reload() {
  if (props.doc.dirty.value) {
    const ok = await ui.confirm({
      title: t.json.text.discardTitle,
      body: t.json.text.discardBody,
      confirmText: t.json.text.discard,
      danger: true,
    })
    if (!ok) return
  }
  await props.doc.open()
}
</script>

<template>
  <div class="jview">
    <div class="toolbar">
      <slot name="lead" />
      <!-- Monaco 自带的格式化器：同 prettyJson，只动空白 -->
      <Btn
        size="sm"
        icon="wand"
        :disabled="!doc.editorReady.value || editorReadonly"
        :title="t.viewer.string.formatJson"
        @click="doc.requestFormat()"
      >
        {{ t.viewer.string.format }}
      </Btn>
      <span class="spacer" />
      <span v-if="doc.binary.value" class="tag tag-warn">{{ t.common.binary }}</span>
      <span v-if="ready" class="muted num" style="font-size: var(--fs-11)">{{ formatBytes(byteLength) }}</span>
      <span class="vsep" />
      <Btn size="sm" icon="refresh" :disabled="doc.saving.value" @click="reload">{{ t.common.refresh }}</Btn>
      <Btn variant="primary" size="sm" icon="check" :disabled="saveDisabled" :title="saveTitle" @click="save">
        {{ t.common.save }}
      </Btn>
    </div>
    <div v-if="scriptingBlocked && !readonly" class="blocked-notes is-head">
      <span>{{ t.viewer.string.saveBlocked(scriptingBlocked) }}</span>
    </div>

    <div v-if="status.status === 'error'" class="emptyline">
      <Icon name="alert-circle" :size="16" />
      <span class="json-load-error selectable">{{ status.message }}</span>
      <!-- 文本超过上限：截断的 JSON 不是 JSON，没有「显示前 N」可言，只能去树里看 -->
      <Btn v-if="status.tooLarge" size="sm" icon="list-tree" @click="emit('openTree')">{{ t.json.text.openTree }}</Btn>
      <Btn v-else size="sm" icon="refresh" @click="doc.open()">{{ t.json.reload }}</Btn>
    </div>
    <template v-else>
      <div v-if="doc.binary.value" class="banner banner-warn json-banner">
        <Icon name="alert-triangle" :size="16" />
        <span>{{ t.json.text.binaryBanner }}</span>
      </div>
      <div v-if="doc.stale.value && doc.dirty.value" class="banner banner-warn json-banner">
        <Icon name="alert-triangle" :size="16" />
        <span>{{ t.json.text.staleDraft }}</span>
      </div>
      <!-- 保存时 key 已经没了：草稿还在编辑器里，先让用户复制，再交给 KeyTab 重取元信息 -->
      <div v-if="doc.problem.value?.keyGone" class="banner banner-danger json-banner">
        <Icon name="alert-circle" :size="16" />
        <span>{{ t.json.text.keyGone }}</span>
        <span class="spacer" />
        <Btn size="sm" icon="copy" @click="doc.copyDraft()">{{ t.json.text.copyDraft }}</Btn>
        <Btn size="sm" icon="refresh" @click="doc.confirmVanished()">{{ t.json.text.recheckKey }}</Btn>
      </div>
      <div v-else-if="doc.problem.value" class="banner banner-danger json-banner">
        <Icon name="alert-circle" :size="16" />
        <span class="selectable">{{ doc.problem.value.message }}</span>
      </div>
      <JsonTextEditor :doc="doc" :read-only="editorReadonly" />
    </template>
  </div>
</template>
