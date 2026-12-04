<script setup lang="ts">
import { keyLabel, isBinaryKey, type KeyId } from '@/lib/redisKey'
import { computed, ref } from 'vue'
import Dlg from '@/components/ui/Dlg.vue'
import Btn from '@/components/ui/Btn.vue'
import Icon from '@/components/ui/Icon.vue'
import { createStreamGroup } from '@/api/redis'
import { toFault } from '@/api/invoke'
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
  const group = name.value === '' ? '<组名>' : name.value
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
  <Dlg v-model:open="open" title="新建消费组" :description="scopeLabel" :width="520" :busy="busy">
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
            <label>组名</label>
            <div class="field-ctl">
              <input
                v-model="name"
                class="input mono grow"
                spellcheck="false"
                placeholder="消费组名"
                aria-label="消费组名"
                @input="error = ''"
              />
            </div>
            <span v-if="taken" class="field-err">已有同名的消费组</span>
            <span v-else class="field-hint">名字按 UTF-8 编码，首尾空格也算在名字里。</span>
          </div>
        </div>

        <div class="form-sec">
          <div class="cap">从哪里开始投递</div>

          <label class="pop-opt">
            <button type="button" class="radio" :class="{ on: start === 'tail' }" :aria-pressed="start === 'tail'" aria-label="只收以后的新消息" @click="start = 'tail'" />
            <span>只收以后的新消息（<span class="mono">$</span>）</span>
          </label>
          <p v-if="start === 'tail'" class="streamtrim-note">Stream 里现有的消息都不会投递给这个组。</p>

          <label class="pop-opt">
            <button type="button" class="radio" :class="{ on: start === 'head' }" :aria-pressed="start === 'head'" aria-label="从头投递全部现有消息" @click="start = 'head'" />
            <span>从头投递全部现有消息（<span class="mono">0</span>）</span>
          </label>
          <p v-if="start === 'head'" class="streamtrim-note">
            Stream 里现有的全部消息都会投递给这个组的消费者，之后的新消息也照常投递。
          </p>

          <label class="pop-opt">
            <button type="button" class="radio" :class="{ on: start === 'id' }" :aria-pressed="start === 'id'" aria-label="从指定 ID 之后" @click="start = 'id'" />
            <span>从指定 ID 之后</span>
            <input
              v-model="afterId"
              class="input mono num grow"
              spellcheck="false"
              placeholder="<毫秒>-<序号>"
              aria-label="起始 ID"
              @focus="start = 'id'"
              @input="error = ''"
            />
          </label>
          <p v-if="start === 'id'" class="streamtrim-note" :class="{ 'is-err': afterId.trim() !== '' && !parsedAfter.ok }">
            <template v-if="afterId.trim() !== '' && !parsedAfter.ok">{{ parsedAfter.reason }}</template>
            <template v-else>ID 大于它的消息会投递给这个组，它本身和更早的不会。</template>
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
        <span>Key 不存在时报错，不会新建</span>
        <span class="bulk-cmd mono">{{ preview }}</span>
      </div>
      <span class="spacer" />
      <Btn :disabled="busy" @click="open = false">取消</Btn>
      <Btn variant="primary" :disabled="!canSubmit" :icon="busy ? 'loader' : undefined" @click="submit">
        {{ busy ? '新建中…' : '新建消费组' }}
      </Btn>
    </template>
  </Dlg>
</template>
