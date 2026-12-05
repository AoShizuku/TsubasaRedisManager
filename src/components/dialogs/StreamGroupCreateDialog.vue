<script setup lang="ts">
import { keyLabel, isBinaryKey, type KeyId } from '@/lib/redisKey'
import { computed, ref } from 'vue'
import Dlg from '@/components/ui/Dlg.vue'
import Btn from '@/components/ui/Btn.vue'
import Icon from '@/components/ui/Icon.vue'
import MarkedText from '@/components/ui/MarkedText.vue'
import { createStreamGroup } from '@/api/redis'
import { toFault } from '@/api/invoke'
import { t } from '@/i18n'
import { base64FromText } from '@/lib/redisText'
import { groupNamed, positionArg, type GroupPosition } from '@/lib/streamGroups'
import { parseStreamId } from '@/lib/streamWrite'
import { useSessionsStore } from '@/stores/sessions'
import type { StreamGroup } from '@/types/ipc'

/**
 * 新建消费组（XGROUP CREATE，不带 MKSTREAM）。
 *
 * 由父组件 `v-if` 挂载，关窗只发 `close`；成功发 `created(组名 base64)`，重读、选中与通知归父组件。
 * 失败写在对话框里、不关窗，同时发 `failed(code)`：key 不在了要走失效路径，其余要不要重读由父组件定。
 * 见 doc/frontend/stream-viewer.md「组管理」。
 */
const props = defineProps<{
  sessionId: string
  keyName: KeyId
  /** 打开时的组表，只用来提前提示重名；服务端照样会拒 */
  groups: StreamGroup[]
}>()
const emit = defineEmits<{ close: []; created: [groupBase64: string]; failed: [code: string] }>()

const sessions = useSessionsStore()
const session = computed(() => sessions.sessions.get(props.sessionId))
const scopeLabel = computed(() => (session.value ? `${session.value.name} / db${session.value.db}` : ''))

const busy = ref(false)
const open = computed({ get: () => true, set: value => { if (!value && !busy.value) emit('close') } })
const error = ref('')

/** 名字按 UTF-8 编码发出去；不 trim —— 名字是字节，首尾空格也是名字的一部分。 */
const name = ref('')
const nameBase64 = computed(() => (name.value === '' ? null : base64FromText(name.value)))
const taken = computed(() => (nameBase64.value === null ? null : groupNamed(props.groups, nameBase64.value)))

const start = ref<GroupPosition['kind']>('tail')
const afterId = ref('')
const parsedAfter = computed(() => parseStreamId(afterId.value))

const position = computed<GroupPosition | null>(() => {
  if (start.value !== 'id') return { kind: start.value }
  return parsedAfter.value.ok ? { kind: 'id', id: parsedAfter.value.value } : null
})

const canSubmit = computed(() => !busy.value && nameBase64.value !== null && !taken.value && position.value !== null)

const preview = computed(() => {
  const group = name.value === '' ? t.streamGroups.command.group : name.value
  return `XGROUP CREATE <key> ${group} ${position.value ? positionArg(position.value) : '…'}`
})

async function submit() {
  const group = nameBase64.value
  const at = position.value
  if (!canSubmit.value || group === null || at === null) return
  busy.value = true
  error.value = ''
  try {
    await createStreamGroup(props.sessionId, props.keyName, group, positionArg(at))
    emit('created', group)
  } catch (cause) {
    const fault = toFault(cause)
    error.value = fault.text
    emit('failed', fault.code)
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <Dlg v-model:open="open" :title="t.streamGroups.create.title" :description="scopeLabel" :width="520" :busy="busy">
    <div class="form">
      <fieldset class="keywrite-fieldset" :disabled="busy">
        <div class="form-sec">
          <div class="cap">{{ t.streamGroups.form.target }}</div>
          <div class="field">
            <label>Key</label>
            <div class="field-ctl">
              <span class="keywrite-key mono selectable">{{ keyLabel(keyName) }}</span>
              <span v-if="isBinaryKey(keyName)" class="key-bin">{{ t.common.binary }}</span>
            </div>
          </div>
          <div class="field">
            <label>{{ t.streamGroups.create.name }}</label>
            <div class="field-ctl">
              <input
                v-model="name"
                class="input mono grow"
                spellcheck="false"
                :placeholder="t.streamGroups.create.namePlaceholder"
                :aria-label="t.streamGroups.create.namePlaceholder"
                @input="error = ''"
              />
            </div>
            <span v-if="taken" class="field-err">{{ t.streamGroups.create.nameTaken }}</span>
            <span v-else class="field-hint">{{ t.streamGroups.create.nameHint }}</span>
          </div>
        </div>

        <div class="form-sec">
          <div class="cap">{{ t.streamGroups.create.start }}</div>

          <label class="pop-opt">
            <button type="button" class="radio" :class="{ on: start === 'tail' }" :aria-pressed="start === 'tail'" :aria-label="t.streamGroups.create.tail" @click="start = 'tail'" />
            <span><MarkedText :text="t.streamGroups.create.tailOption" code-tag="span" code-class="mono" /></span>
          </label>
          <p v-if="start === 'tail'" class="streamtrim-note">{{ t.streamGroups.create.tailNote }}</p>

          <label class="pop-opt">
            <button type="button" class="radio" :class="{ on: start === 'head' }" :aria-pressed="start === 'head'" :aria-label="t.streamGroups.create.head" @click="start = 'head'" />
            <span><MarkedText :text="t.streamGroups.create.headOption" code-tag="span" code-class="mono" /></span>
          </label>
          <p v-if="start === 'head'" class="streamtrim-note">{{ t.streamGroups.create.headNote }}</p>

          <label class="pop-opt">
            <button type="button" class="radio" :class="{ on: start === 'id' }" :aria-pressed="start === 'id'" :aria-label="t.streamGroups.create.after" @click="start = 'id'" />
            <span>{{ t.streamGroups.create.after }}</span>
            <input
              v-model="afterId"
              class="input mono num grow"
              spellcheck="false"
              :placeholder="t.streamGroups.form.idPlaceholder"
              :aria-label="t.streamGroups.create.afterId"
              @focus="start = 'id'"
              @input="error = ''"
            />
          </label>
          <p v-if="start === 'id'" class="streamtrim-note" :class="{ 'is-err': afterId.trim() !== '' && !parsedAfter.ok }">
            <template v-if="afterId.trim() !== '' && !parsedAfter.ok">{{ parsedAfter.reason }}</template>
            <template v-else>{{ t.streamGroups.create.afterNote }}</template>
          </p>
        </div>
      </fieldset>

      <div v-if="error" class="banner banner-danger selectable" style="margin-top: 14px" role="alert">
        <Icon name="alert-triangle" :size="16" />
        <span>{{ error }}</span>
      </div>
    </div>

    <template #footer>
      <div class="bulk-note">
        <span>{{ t.streamGroups.create.footer }}</span>
        <span class="bulk-cmd mono">{{ preview }}</span>
      </div>
      <span class="spacer" />
      <Btn :disabled="busy" @click="open = false">{{ t.common.cancel }}</Btn>
      <Btn variant="primary" :disabled="!canSubmit" :icon="busy ? 'loader' : undefined" @click="submit">
        {{ busy ? t.streamGroups.create.creating : t.streamGroups.create.title }}
      </Btn>
    </template>
  </Dlg>
</template>
