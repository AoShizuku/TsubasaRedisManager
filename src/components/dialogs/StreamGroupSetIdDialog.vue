<script setup lang="ts">
import { keyLabel, isBinaryKey, type KeyId } from '@/lib/redisKey'
import { computed, ref } from 'vue'
import Dlg from '@/components/ui/Dlg.vue'
import Btn from '@/components/ui/Btn.vue'
import Icon from '@/components/ui/Icon.vue'
import MarkedText from '@/components/ui/MarkedText.vue'
import { setStreamGroupId } from '@/api/redis'
import { toFault } from '@/api/invoke'
import { t } from '@/i18n'
import { base64Of, textOf } from '@/lib/redisText'
import { positionArg, readPositionEffect, type GroupPosition } from '@/lib/streamGroups'
import { parseStreamId } from '@/lib/streamWrite'
import { useSessionsStore } from '@/stores/sessions'
import type { StreamGroup } from '@/types/ipc'

/**
 * 设置消费组的读取位置（XGROUP SETID）。界面上不叫 group ID / last-delivered-id：
 * 用户关心的是「这个组接下来从哪条开始收」，last-delivered-id 只作为当前值原样列出。
 *
 * 由父组件 `v-if` 挂载，`group` 是打开前重读的快照。关窗只发 `close`；成功发 `done(新位置)`，
 * 重读与通知归父组件。失败写在对话框里、不关窗，同时发 `failed(code)`。
 * 见 doc/frontend/stream-viewer.md「组管理」。
 */
const props = defineProps<{
  sessionId: string
  keyName: KeyId
  group: StreamGroup
}>()
const emit = defineEmits<{ close: []; done: [position: string]; failed: [code: string] }>()

const sessions = useSessionsStore()
const session = computed(() => sessions.sessions.get(props.sessionId))
const scopeLabel = computed(() => (session.value ? `${session.value.name} / db${session.value.db}` : ''))

const busy = ref(false)
const open = computed({ get: () => true, set: value => { if (!value && !busy.value) emit('close') } })
const error = ref('')

const current = computed(() => props.group.lastDeliveredId)

const target = ref<GroupPosition['kind']>('id')
/** 默认填当前位置，即默认不动：方向由用户自己改出来 */
const idText = ref(props.group.lastDeliveredId)
const parsedId = computed(() => parseStreamId(idText.value))

const position = computed<GroupPosition | null>(() => {
  if (target.value !== 'id') return { kind: target.value }
  return parsedId.value.ok ? { kind: 'id', id: parsedId.value.value } : null
})
const effect = computed(() => (position.value ? readPositionEffect(current.value, position.value) : null))

const canSubmit = computed(() => !busy.value && position.value !== null && effect.value !== 'same')

/** 往前调与跳到末尾会让这个组漏掉一段消息，按危险操作处理；往回调只是再投递一次。 */
const skips = computed(() => effect.value === 'forward' || effect.value === 'tail')

const submitLabel = computed(() => {
  const text = t.streamGroups.setId
  if (busy.value) return text.setting
  if (effect.value === 'back') return text.submitBack
  if (effect.value === 'forward') return text.submitForward
  if (effect.value === 'tail') return text.submitTail
  return text.title
})

/** 新位置的参数形态（`0` / `$` / ID），后果的句子里要写出来。 */
const targetArg = computed(() => (position.value ? positionArg(position.value) : ''))

const preview = computed(
  () => `XGROUP SETID <key> ${textOf(props.group.name)} ${position.value ? positionArg(position.value) : '…'}`,
)

async function submit() {
  const at = position.value
  if (!canSubmit.value || at === null) return
  busy.value = true
  error.value = ''
  try {
    const arg = positionArg(at)
    await setStreamGroupId(props.sessionId, props.keyName, base64Of(props.group.name), arg)
    emit('done', arg)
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
  <Dlg v-model:open="open" :title="t.streamGroups.setId.title" :description="scopeLabel" :width="540" :busy="busy">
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
            <label>{{ t.streamGroups.form.group }}</label>
            <div class="field-ctl">
              <span class="keywrite-key mono selectable">{{ textOf(group.name) }}</span>
            </div>
          </div>
          <div class="field">
            <label>{{ t.streamGroups.setId.current }}</label>
            <div class="field-ctl">
              <span class="mono selectable">{{ current }}</span>
              <span v-if="group.lag !== null" class="muted num">{{ t.streamGroups.setId.currentLag(group.lag) }}</span>
            </div>
            <span class="field-hint">{{ t.streamGroups.setId.currentHint }}</span>
          </div>
        </div>

        <div class="form-sec">
          <div class="cap">{{ t.streamGroups.setId.target }}</div>

          <label class="pop-opt">
            <button type="button" class="radio" :class="{ on: target === 'id' }" :aria-pressed="target === 'id'" :aria-label="t.streamGroups.setId.id" @click="target = 'id'" />
            <span>{{ t.streamGroups.setId.id }}</span>
            <input
              v-model="idText"
              class="input mono num grow"
              spellcheck="false"
              :placeholder="t.streamGroups.form.idPlaceholder"
              :aria-label="t.streamGroups.setId.idInput"
              @focus="target = 'id'"
              @input="error = ''"
            />
          </label>
          <p v-if="target === 'id' && !parsedId.ok" class="streamtrim-note is-err">{{ parsedId.reason }}</p>

          <label class="pop-opt">
            <button type="button" class="radio" :class="{ on: target === 'head' }" :aria-pressed="target === 'head'" :aria-label="t.streamGroups.setId.head" @click="target = 'head'" />
            <span><MarkedText :text="t.streamGroups.setId.headOption" code-tag="span" code-class="mono" /></span>
          </label>

          <label class="pop-opt">
            <button type="button" class="radio" :class="{ on: target === 'tail' }" :aria-pressed="target === 'tail'" :aria-label="t.streamGroups.setId.tail" @click="target = 'tail'" />
            <span><MarkedText :text="t.streamGroups.setId.tailOption" code-tag="span" code-class="mono" /></span>
          </label>
        </div>

        <div class="form-sec">
          <div class="cap">{{ t.streamGroups.setId.effect }}</div>
          <p class="streamgroup-effect">
            <template v-if="effect === null">{{ t.streamGroups.setId.effectNone }}</template>
            <template v-else-if="effect === 'same'">{{ t.streamGroups.setId.effectSame }}</template>
            <MarkedText
              v-else-if="effect === 'back' && target === 'head'"
              :text="t.streamGroups.setId.effectBackToHead(current)"
              code-tag="span"
              code-class="mono"
            />
            <MarkedText
              v-else-if="effect === 'back'"
              :text="t.streamGroups.setId.effectBack(targetArg, current)"
              code-tag="span"
              code-class="mono"
            />
            <MarkedText
              v-else-if="effect === 'forward'"
              :text="t.streamGroups.setId.effectForward(current, targetArg)"
              code-tag="span"
              code-class="mono"
            />
            <template v-else-if="effect === 'tail'">
              {{ t.streamGroups.setId.effectTail }}
              <MarkedText
                v-if="group.lag !== null"
                :text="t.streamGroups.setId.effectTailLag(group.lag)"
                bold-class="num"
              />
            </template>
            <template v-else>{{ t.streamGroups.setId.effectUnknown }}</template>
          </p>
          <p v-if="effect === 'back'" class="streamgroup-effect">{{ t.streamGroups.setId.redeliverNote }}</p>
          <p class="streamgroup-effect">{{ t.streamGroups.setId.pendingUntouched }}</p>
        </div>
      </fieldset>

      <div v-if="error" class="banner banner-danger selectable" style="margin-top: 14px" role="alert">
        <Icon name="alert-triangle" :size="16" />
        <span>{{ error }}</span>
      </div>
    </div>

    <template #footer>
      <div class="bulk-note">
        <span>{{ t.streamGroups.setId.footer }}</span>
        <span class="bulk-cmd mono">{{ preview }}</span>
      </div>
      <span class="spacer" />
      <Btn :disabled="busy" @click="open = false">{{ t.common.cancel }}</Btn>
      <Btn
        :variant="skips ? 'dangerSolid' : 'primary'"
        :disabled="!canSubmit"
        :icon="busy ? 'loader' : undefined"
        @click="submit"
      >
        {{ submitLabel }}
      </Btn>
    </template>
  </Dlg>
</template>
