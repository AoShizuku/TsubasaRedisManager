<script setup lang="ts">
import { keyLabel, isBinaryKey, type KeyId } from '@/lib/redisKey'
import { computed, ref } from 'vue'
import Dlg from '@/components/ui/Dlg.vue'
import Btn from '@/components/ui/Btn.vue'
import Icon from '@/components/ui/Icon.vue'
import StreamRefPolicyPicker from './StreamRefPolicyPicker.vue'
import { deleteStreamEntriesByPolicy } from '@/api/redis'
import { toFault } from '@/api/invoke'
import { entryRefPolicies } from '@/lib/streamWrite'
import { useSessionsStore } from '@/stores/sessions'
import { t } from '@/i18n'
import type { StreamDeleteOutcome, StreamRefPolicy } from '@/types/ipc'

/**
 * 条目页「删除勾选」在能力 streamRefPolicy 可用时的确认对话框（XDELEX）：在确认删除的同时选引用策略。
 *
 * 由父组件 `v-if` 挂载，关窗只发 `close`；成功发 `deleted(ids, 逐 ID 结局)`，移除行与通知归父组件。
 * 失败写在对话框里、不关窗，同时发 `failed(code)`。见 doc/frontend/stream-viewer.md「删除勾选的条目」。
 */
const props = defineProps<{
  sessionId: string
  keyName: KeyId
  /** 勾选的 ID，按表里的顺序 */
  ids: string[]
  /** 消费组警告（有待确认消息，或消费组读取失败）；只在保留引用时才成立，那时醒目显示 */
  pendingWarning: string | null
}>()
const emit = defineEmits<{
  close: []
  deleted: [ids: string[], outcomes: StreamDeleteOutcome[]]
  failed: [code: string]
}>()

const sessions = useSessionsStore()
const session = computed(() => sessions.sessions.get(props.sessionId))
const scopeLabel = computed(() => (session.value ? `${session.value.name} / db${session.value.db}` : ''))

const busy = ref(false)
const open = computed({ get: () => true, set: value => { if (!value && !busy.value) emit('close') } })
const error = ref('')

/** 默认 keepRef：与能力不可用时的 XDEL 行为一致。 */
const policy = ref<StreamRefPolicy>('keepRef')

/** 只列开头几个：几千个 ID 全列出来没人看。 */
const idsPreview = computed(() => {
  const head = props.ids.slice(0, 5).join('  ')
  return props.ids.length > 5 ? t.stream.idsPreviewMore(head, props.ids.length - 5) : head
})

const refPolicies = computed(entryRefPolicies)

const preview = computed(
  () => `XDELEX <key> ${policy.value.toUpperCase()} IDS ${props.ids.length} ${t.stream.delete.idsArg(props.ids.length)}`,
)

async function submit() {
  if (busy.value || !props.ids.length) return
  busy.value = true
  error.value = ''
  try {
    const outcomes = await deleteStreamEntriesByPolicy(props.sessionId, props.keyName, props.ids, policy.value)
    emit('deleted', props.ids, outcomes)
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
  <Dlg v-model:open="open" :title="t.stream.delete.title" :description="scopeLabel" :width="540" :busy="busy">
    <div class="form">
      <!-- 悬空只在保留引用时发生；换成别的策略，这句话就不成立了 -->
      <div v-if="pendingWarning && policy === 'keepRef'" class="banner banner-warn" style="margin-bottom: 14px" role="alert">
        <Icon name="alert-triangle" :size="16" />
        <span>{{ t.stream.delete.warning(pendingWarning, t.stream.refPolicy.delRef.label) }}</span>
      </div>

      <fieldset class="keywrite-fieldset" :disabled="busy">
        <div class="form-sec">
          <div class="cap">{{ t.common.target }}</div>
          <div class="field">
            <label>Key</label>
            <div class="field-ctl">
              <span class="keywrite-key mono selectable">{{ keyLabel(keyName) }}</span>
              <span v-if="isBinaryKey(keyName)" class="key-bin">{{ t.common.binary }}</span>
            </div>
          </div>
          <div class="field">
            <label>{{ t.stream.delete.entries }}</label>
            <div class="field-ctl streamclaim-ids">
              <span class="num">{{ t.stream.entryCount(ids.length) }}</span>
              <span class="mono selectable streamclaim-id-list">{{ idsPreview }}</span>
            </div>
          </div>
        </div>

        <div class="form-sec">
          <div class="cap">{{ t.stream.refsSection }}</div>
          <StreamRefPolicyPicker v-model="policy" :options="refPolicies" />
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
          {{ t.stream.delete.footer }}
        </span>
        <span class="bulk-cmd mono">{{ preview }}</span>
      </div>
      <span class="spacer" />
      <Btn :disabled="busy" @click="open = false">{{ t.common.cancel }}</Btn>
      <Btn variant="dangerSolid" :disabled="busy || !ids.length" :icon="busy ? 'loader' : undefined" @click="submit">
        <span class="num">
          {{
            busy
              ? t.stream.delete.deleting
              : policy === 'acked'
                ? t.stream.delete.submitUpTo(ids.length)
                : t.stream.delete.submit(ids.length)
          }}
        </span>
      </Btn>
    </template>
  </Dlg>
</template>
