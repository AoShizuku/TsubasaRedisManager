<script setup lang="ts">
import { keyLabel, isBinaryKey, type KeyId } from '@/lib/redisKey'
import { computed, ref } from 'vue'
import Dlg from '@/components/ui/Dlg.vue'
import Btn from '@/components/ui/Btn.vue'
import Icon from '@/components/ui/Icon.vue'
import { setStreamGroupId } from '@/api/redis'
import { toFault } from '@/api/invoke'
import { formatCount } from '@/lib/format'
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
  if (busy.value) return '设置中…'
  if (effect.value === 'back') return '往回调，重新投递'
  if (effect.value === 'forward') return '往前调，跳过这些消息'
  if (effect.value === 'tail') return '跳到末尾'
  return '设置读取位置'
})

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
  <Dlg v-model:open="open" title="设置读取位置" :description="scopeLabel" :width="540" :busy="busy">
    <div class="form">
      <fieldset class="keywrite-fieldset" :disabled="busy">
        <div class="form-sec">
          <div class="cap">目标</div>
          <div class="field">
            <label>Key</label>
            <div class="field-ctl">
              <span class="keywrite-key mono selectable">{{ keyLabel(keyName) }}</span>
              <span v-if="isBinaryKey(keyName)" class="key-bin">二进制</span>
            </div>
          </div>
          <div class="field">
            <label>消费组</label>
            <div class="field-ctl">
              <span class="keywrite-key mono selectable">{{ textOf(group.name) }}</span>
            </div>
          </div>
          <div class="field">
            <label>当前位置</label>
            <div class="field-ctl">
              <span class="mono selectable">{{ current }}</span>
              <span v-if="group.lag !== null" class="muted num">（滞后 {{ formatCount(group.lag) }} 条）</span>
            </div>
            <span class="field-hint">最后一次投递给这个组的消息 ID（last-delivered-id），组接下来从它之后开始收</span>
          </div>
        </div>

        <div class="form-sec">
          <div class="cap">新位置</div>

          <label class="pop-opt">
            <button type="button" class="radio" :class="{ on: target === 'id' }" :aria-pressed="target === 'id'" aria-label="指定 ID" @click="target = 'id'" />
            <span>指定 ID</span>
            <input
              v-model="idText"
              class="input mono num grow"
              spellcheck="false"
              placeholder="<毫秒>-<序号>"
              aria-label="新的读取位置"
              @focus="target = 'id'"
              @input="error = ''"
            />
          </label>
          <p v-if="target === 'id' && !parsedId.ok" class="streamtrim-note is-err">{{ parsedId.reason }}</p>

          <label class="pop-opt">
            <button type="button" class="radio" :class="{ on: target === 'head' }" :aria-pressed="target === 'head'" aria-label="回到开头" @click="target = 'head'" />
            <span>回到开头（<span class="mono">0</span>）</span>
          </label>

          <label class="pop-opt">
            <button type="button" class="radio" :class="{ on: target === 'tail' }" :aria-pressed="target === 'tail'" aria-label="跳到末尾" @click="target = 'tail'" />
            <span>跳到末尾（<span class="mono">$</span>）</span>
          </label>
        </div>

        <div class="form-sec">
          <div class="cap">后果</div>
          <p class="streamgroup-effect">
            <template v-if="effect === null">填好新位置后在这里说明会发生什么。</template>
            <template v-else-if="effect === 'same'">与当前位置相同，不会有变化。</template>
            <template v-else-if="effect === 'back' && target === 'head'">
              ID 不大于 <span class="mono">{{ current }}</span> 的消息会重新投递给这个组。
            </template>
            <template v-else-if="effect === 'back'">
              ID 大于 <span class="mono">{{ position && positionArg(position) }}</span>、不大于
              <span class="mono">{{ current }}</span> 的消息会重新投递给这个组。
            </template>
            <template v-else-if="effect === 'forward'">
              ID 大于 <span class="mono">{{ current }}</span>、不大于
              <span class="mono">{{ position && positionArg(position) }}</span> 的消息，这个组再也收不到。
            </template>
            <template v-else-if="effect === 'tail'">
              还没投递给这个组的消息全部跳过，这个组再也收不到，之后只收新消息。
              <template v-if="group.lag !== null">打开时滞后 <b class="num">{{ formatCount(group.lag) }}</b> 条。</template>
            </template>
            <template v-else>当前位置认不出来，无法判断方向。</template>
          </p>
          <p v-if="effect === 'back'" class="streamgroup-effect">
            其中还在待确认列表里的，被重新读到时转给读到它的消费者，投递次数重置为 1。
          </p>
          <p class="streamgroup-effect">不改动待确认列表：已投递、未确认的消息照旧留在原持有者手里。</p>
        </div>
      </fieldset>

      <div v-if="error" class="banner banner-danger selectable" style="margin-top: 14px" role="alert">
        <Icon name="alert-triangle" :size="16" />
        <span>{{ error }}</span>
      </div>
    </div>

    <template #footer>
      <div class="bulk-note">
        <span>只改这个组下一次从哪里读</span>
        <span class="bulk-cmd mono">{{ preview }}</span>
      </div>
      <span class="spacer" />
      <Btn :disabled="busy" @click="open = false">取消</Btn>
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
