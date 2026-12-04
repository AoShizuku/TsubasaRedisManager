<script setup lang="ts">
import { keyLabel, isBinaryKey, type KeyId } from '@/lib/redisKey'
import { computed, ref } from 'vue'
import Dlg from '@/components/ui/Dlg.vue'
import Btn from '@/components/ui/Btn.vue'
import Icon from '@/components/ui/Icon.vue'
import StreamRefPolicyPicker from './StreamRefPolicyPicker.vue'
import { ackDeleteStreamPending } from '@/api/redis'
import { toFault } from '@/api/invoke'
import { formatCount } from '@/lib/format'
import { base64Of, textOf } from '@/lib/redisText'
import { ACK_REF_POLICIES } from '@/lib/streamGroups'
import { useSessionsStore } from '@/stores/sessions'
import type { RedisText, StreamDeleteOutcome, StreamPendingEntry, StreamRefPolicy } from '@/types/ipc'

/**
 * 确认并删除勾选的待确认消息（XACKDEL）：在这个组里确认，再按策略删除条目、处理其他组的引用。
 *
 * 由父组件 `v-if` 挂载，关窗只发 `close`；成功发 `done(逐 ID 结局)`，重读与通知归父组件。
 * 失败写在对话框里、不关窗，同时发 `failed(code)`。见 doc/frontend/stream-viewer.md「确认并删除」。
 */
const props = defineProps<{
  sessionId: string
  keyName: KeyId
  groupName: RedisText
  /** 勾选的行，按表里的顺序 */
  entries: StreamPendingEntry[]
  /** 打开时组表里除这个组以外还有几个组：没有其他组时三种策略的结果一样 */
  otherGroups: number
}>()
const emit = defineEmits<{ close: []; done: [outcomes: StreamDeleteOutcome[]]; failed: [code: string] }>()

const sessions = useSessionsStore()
const session = computed(() => sessions.sessions.get(props.sessionId))
const scopeLabel = computed(() => (session.value ? `${session.value.name} / db${session.value.db}` : ''))

const busy = ref(false)
const open = computed({ get: () => true, set: value => { if (!value && !busy.value) emit('close') } })
const error = ref('')

const ids = computed(() => props.entries.map((entry) => entry.id))
/** 只列开头几个，同认领对话框。 */
const idsPreview = computed(() => {
  const head = ids.value.slice(0, 5).join('  ')
  return ids.value.length > 5 ? `${head}  …另 ${formatCount(ids.value.length - 5)} 条` : head
})

/** 默认 acked：三者里唯一不动其他组的，见 `ACK_REF_POLICIES`。 */
const policy = ref<StreamRefPolicy>('acked')

const preview = computed(
  () =>
    `XACKDEL <key> ${textOf(props.groupName)} ${policy.value.toUpperCase()} IDS ${ids.value.length} <${formatCount(ids.value.length)} 个 ID>`,
)

async function submit() {
  if (busy.value || !ids.value.length) return
  busy.value = true
  error.value = ''
  try {
    const outcomes = await ackDeleteStreamPending(
      props.sessionId,
      props.keyName,
      base64Of(props.groupName),
      ids.value,
      policy.value,
    )
    emit('done', outcomes)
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
  <Dlg v-model:open="open" title="确认并删除消息" :description="scopeLabel" :width="560" :busy="busy">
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
              <span class="keywrite-key mono selectable">{{ textOf(groupName) }}</span>
            </div>
          </div>
          <div class="field">
            <label>消息</label>
            <div class="field-ctl streamclaim-ids">
              <span class="num">{{ formatCount(ids.length) }} 条</span>
              <span class="mono selectable streamclaim-id-list">{{ idsPreview }}</span>
            </div>
          </div>
        </div>

        <div class="form-sec">
          <div class="cap">在这个组</div>
          <p class="streamgroup-effect">
            这些消息从待确认列表移除，之后不会再投递给这个组的任何消费者，不可撤销（同「确认」）。三种策略都会先确认。
          </p>
        </div>

        <div class="form-sec">
          <div class="cap">条目与其他组</div>
          <p class="streamgroup-effect">
            <template v-if="otherGroups > 0">这个 Stream 另有 <b class="num">{{ formatCount(otherGroups) }}</b> 个消费组。</template>
            <template v-else>这个 Stream 没有其他消费组，三种策略的结果相同：确认后删除条目。</template>
          </p>
          <StreamRefPolicyPicker v-model="policy" :options="ACK_REF_POLICIES" />
        </div>
      </fieldset>

      <div v-if="error" class="banner banner-danger selectable" style="margin-top: 14px" role="alert">
        <Icon name="alert-triangle" :size="16" />
        <span>{{ error }}</span>
      </div>
    </div>

    <template #footer>
      <div class="bulk-note">
        <span class="bulk-danger">
          <Icon name="alert-triangle" :size="12" />
          删除的条目不可恢复
        </span>
        <span class="bulk-cmd mono">{{ preview }}</span>
      </div>
      <span class="spacer" />
      <Btn :disabled="busy" @click="open = false">取消</Btn>
      <Btn variant="dangerSolid" :disabled="busy || !ids.length" :icon="busy ? 'loader' : undefined" @click="submit">
        <span class="num">{{ busy ? '处理中…' : `确认并删除 ${formatCount(ids.length)} 条` }}</span>
      </Btn>
    </template>
  </Dlg>
</template>
