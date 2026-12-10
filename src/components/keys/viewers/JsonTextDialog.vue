<script setup lang="ts">
import { computed, onMounted } from 'vue'
import Btn from '@/components/ui/Btn.vue'
import Dlg from '@/components/ui/Dlg.vue'
import Icon from '@/components/ui/Icon.vue'
import JsonCrumbs from './JsonCrumbs.vue'
import JsonTextEditor from './JsonTextEditor.vue'
import { useJsonTextDoc } from './useJsonTextDoc'
import { formatBytes } from '@/lib/format'
import { utf8Length } from '@/lib/jsonText'
import { jsonNameLabel, type JsonEditTarget, type JsonNodeRef } from '@/lib/jsonTree'
import type { KeyId } from '@/lib/redisKey'
import { useUiStore } from '@/stores/ui'
import { t } from '@/i18n'

/**
 * 「以文本编辑 / 查看」一个子节点：对话框里一个 Monaco。根节点不走这里，根的文本就是文本视图。
 * 先预检估计大小（超限不发 GET），再读文本；保存是 `JSON.SET … XX` 写这一个路径（子路径写保留 key 的 TTL）。
 * 无法按路径访问的字段打开的是父节点，读完把光标放到这个字段的键上。见 doc/frontend/json-viewer.md「以文本编辑」。
 */
const props = defineProps<{
  sessionId: string
  keyName: KeyId
  readonly: boolean
  target: JsonEditTarget
}>()
const emit = defineEmits<{
  close: []
  /** 写成功：调用方刷新树上的这个节点、刷新元信息 */
  saved: [ref: JsonNodeRef]
  vanished: []
}>()

const ui = useUiStore()

const doc = useJsonTextDoc({
  sessionId: props.sessionId,
  keyName: props.keyName,
  path: props.target.ref.path,
  onVanished: () => emit('vanished'),
})

const status = computed(() => doc.status.value)
const ready = computed(() => status.value.status === 'ready')
/** 不能改：只读会话，或原文含非 UTF-8 */
const locked = computed(() => props.readonly || doc.binary.value)
/** 编辑器只读：不能改，或者正在保存 / 正在读 */
const editorReadonly = computed(() => locked.value || doc.busy.value)
const focusName = computed(() => props.target.focusName)

onMounted(async () => {
  await doc.open(true)
  const name = focusName.value
  if (name && doc.status.value.status === 'ready' && !doc.revealKey(name)) {
    ui.notify('warn', t.json.text.keyMissing(jsonNameLabel(name) || t.json.emptyName))
  }
})

/**
 * 打不开时的说明。为一个无法按路径访问的字段打开父节点、父节点又超限：如实说这个字段在这个服务端上访问不到，
 * 不只是「太大」—— 它没有别的路可走。
 */
const unavailable = computed(() => {
  const current = status.value
  if (current.status === 'blocked') {
    return focusName.value
      ? t.json.edit.unreachable
      : t.json.edit.blocked(formatBytes(current.memory), formatBytes(current.limit))
  }
  if (current.status === 'error') return current.tooLarge && focusName.value ? t.json.edit.unreachable : current.message
  return null
})

const title = computed(() => (props.readonly ? t.json.edit.titleReadonly : t.json.edit.title))

const saveDisabled = computed(() => locked.value || doc.busy.value || !doc.dirty.value)

const byteLength = computed(() => utf8Length(doc.text.value))

/** 关对话框：有草稿先确认，不悄悄丢掉。保存进行中不关 */
async function requestClose() {
  if (doc.saving.value) return
  if (doc.dirty.value) {
    const ok = await ui.confirm({
      title: t.json.text.discardTitle,
      body: t.json.edit.discardBody,
      confirmText: t.json.text.discard,
      danger: true,
    })
    if (!ok) return
  }
  emit('close')
}

const open = computed({
  get: () => true,
  set: (value: boolean) => {
    if (!value) void requestClose()
  },
})

/**
 * 写成功：调用方刷新树。对话框只在编辑器里没有新改动时才关 —— 保存期间编辑器只读，按说不会有，
 * 但有的话关掉就是悄悄丢掉它们。
 */
async function save() {
  if (!(await doc.save())) return
  emit('saved', props.target.ref)
  if (doc.dirty.value) doc.markStale()
  else emit('close')
}
</script>

<template>
  <Dlg v-model:open="open" :title="title" :width="860" :busy="doc.saving.value" fixed-layers>
    <div class="jdlg">
      <div class="toolbar">
        <JsonCrumbs :trail="target.ref.trail" />
        <span class="spacer" />
        <span v-if="doc.binary.value" class="tag tag-warn">{{ t.common.binary }}</span>
        <span v-if="ready" class="muted num" style="font-size: var(--fs-11)">{{ formatBytes(byteLength) }}</span>
        <Btn
          size="sm"
          icon="wand"
          :disabled="!doc.editorReady.value || editorReadonly"
          :title="t.viewer.string.formatJson"
          @click="doc.requestFormat()"
        >
          {{ t.viewer.string.format }}
        </Btn>
      </div>

      <div v-if="status.status === 'checking'" class="emptyline">
        <Icon name="loader" :size="16" />
        <span>{{ t.json.edit.checking }}</span>
      </div>
      <div v-else-if="unavailable" class="emptyline">
        <Icon name="alert-circle" :size="16" />
        <span class="json-load-error selectable">{{ unavailable }}</span>
      </div>
      <template v-else>
        <div v-if="doc.binary.value" class="banner banner-warn json-banner">
          <Icon name="alert-triangle" :size="16" />
          <span>{{ t.json.text.binaryBanner }}</span>
        </div>
        <!-- 保存时 key 已经没了：草稿还在，先让用户复制，再交给 KeyTab 重取元信息 -->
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

    <template #footer>
      <span v-if="!readonly" class="bulk-note">{{ t.json.edit.note }}</span>
      <span v-else class="spacer" />
      <Btn :disabled="doc.saving.value" @click="requestClose">{{ readonly ? t.common.close : t.common.cancel }}</Btn>
      <Btn v-if="!readonly" variant="primary" :disabled="saveDisabled" @click="save">
        {{ doc.saving.value ? t.common.processing : t.common.save }}
      </Btn>
    </template>
  </Dlg>
</template>
