<script setup lang="ts">
import { keyLabel, isBinaryKey, type KeyId } from '@/lib/redisKey'
import { computed, ref, watch } from 'vue'
import Dlg from '@/components/ui/Dlg.vue'
import Btn from '@/components/ui/Btn.vue'
import Icon from '@/components/ui/Icon.vue'
import StreamConsumerPicker from './StreamConsumerPicker.vue'
import StreamGroupsMarkup from './StreamGroupsMarkup.vue'
import { claimStreamPending } from '@/api/redis'
import { toFault } from '@/api/invoke'
import { t } from '@/i18n'
import { formatDuration } from '@/lib/format'
import { base64Of, textOf } from '@/lib/redisText'
import { isReleasedEntry, minIdleOf, parseClaimIdle, type ConsumerTarget } from '@/lib/streamGroups'
import { useSessionsStore } from '@/stores/sessions'
import type { RedisText, StreamConsumer, StreamPendingEntry } from '@/types/ipc'

/**
 * 把勾选的待确认消息认领给一个消费者（XCLAIM … JUSTID）。
 *
 * 由父组件 `v-if` 挂载，关窗只发 `close`；成功发 `claimed(认领到的 ID, 目标消费者的显示名)`，
 * 重读与通知归父组件。失败写在对话框里、不关窗，同时发 `failed(code)`：可能已经认领了一部分，
 * 父组件据此决定要不要重读。见 doc/frontend/stream-viewer.md「确认与认领」。
 */
const props = defineProps<{
  sessionId: string
  keyName: KeyId
  groupName: RedisText
  /** 勾选的行，按表里的顺序 */
  entries: StreamPendingEntry[]
  consumers: StreamConsumer[]
  /** 消费者列表的读取状态，见 StreamConsumerPicker */
  consumersStatus: 'loading' | 'ok' | 'error'
}>()
const emit = defineEmits<{ close: []; claimed: [ids: string[], consumer: string]; failed: [code: string] }>()

const sessions = useSessionsStore()
const session = computed(() => sessions.sessions.get(props.sessionId))
const scopeLabel = computed(() => (session.value ? `${session.value.name} / db${session.value.db}` : ''))

const busy = ref(false)
const open = computed({ get: () => true, set: value => { if (!value && !busy.value) emit('close') } })
const error = ref('')

const ids = computed(() => props.entries.map((entry) => entry.id))
/** 确认框式的 ID 清单：几千个 ID 全列出来没人看，只列开头几个。 */
const idsPreview = computed(() => {
  const head = ids.value.slice(0, 5).join('  ')
  return ids.value.length > 5 ? t.streamGroups.idsPreview(head, ids.value.length - 5) : head
})

/* ── 目标消费者 ───────────────────────────────────────── */

/**
 * 默认选一个不持有这些消息的已有消费者（`StreamConsumerPicker` 的 `avoid`）：认领给原持有者只是把闲置清零。
 * 都是持有者（或只有一个消费者）时退回第一个；没有消费者时默认「新名字」。
 */
const holders = new Set(props.entries.map((entry) => base64Of(entry.consumer)))
const target = ref<ConsumerTarget | null>(null)
// 按名字比：失败后父组件重读消费者列表，选择器会重新给出一个同名的对象，那不是用户改了目标，错误要留着
watch(
  () => target.value?.base64,
  () => {
    error.value = ''
  },
)

/* ── 最小闲置时间 ─────────────────────────────────────── */

const defaultIdle = minIdleOf(props.entries)
/** 勾选里有几条是已释放的（闲置 -1）：默认值不看它们，说明里要写出来。 */
const releasedCount = props.entries.filter(isReleasedEntry).length
const allReleased = releasedCount > 0 && releasedCount === props.entries.length
const idleText = ref(String(defaultIdle))
const idle = computed(() => parseClaimIdle(idleText.value))

const canSubmit = computed(() => !busy.value && target.value !== null && idle.value.ok && ids.value.length > 0)

const preview = computed(() => {
  const consumer = target.value ? target.value.label : t.streamGroups.command.consumer
  const minIdle = idle.value.ok ? String(idle.value.ms) : '…'
  return `XCLAIM <key> ${textOf(props.groupName)} ${consumer} ${minIdle} ${t.streamGroups.command.ids(ids.value.length)} JUSTID`
})

async function submit() {
  const consumer = target.value
  const parsed = idle.value
  if (!canSubmit.value || !consumer || !parsed.ok) return
  busy.value = true
  error.value = ''
  try {
    const claimed = await claimStreamPending(
      props.sessionId,
      props.keyName,
      base64Of(props.groupName),
      consumer.base64,
      parsed.ms,
      ids.value,
    )
    emit('claimed', claimed, consumer.label)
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
  <Dlg v-model:open="open" :title="t.streamGroups.claim.title" :description="scopeLabel" :width="540" :busy="busy">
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
              <span class="keywrite-key mono selectable">{{ textOf(groupName) }}</span>
            </div>
          </div>
          <div class="field">
            <label>{{ t.streamGroups.form.entries }}</label>
            <div class="field-ctl streamclaim-ids">
              <span class="num">{{ t.streamGroups.form.entryCount(ids.length) }}</span>
              <span class="mono selectable streamclaim-id-list">{{ idsPreview }}</span>
            </div>
          </div>
        </div>

        <div class="form-sec">
          <div class="cap">{{ t.streamGroups.form.claimTo }}</div>
          <StreamConsumerPicker v-model="target" :consumers="consumers" :status="consumersStatus" :avoid="holders" />
        </div>

        <div class="form-sec">
          <div class="cap">{{ t.streamGroups.claim.minIdle }}</div>
          <label class="pop-opt">
            <StreamGroupsMarkup :text="t.streamGroups.claim.minIdleRow">
              <template #input>
                <input
                  v-model="idleText"
                  class="input num w-120"
                  inputmode="numeric"
                  :aria-label="t.streamGroups.claim.minIdleInput"
                  @input="error = ''"
                />
              </template>
            </StreamGroupsMarkup>
            <span v-if="idle.ok" class="muted num">{{ t.streamGroups.form.durationAside(formatDuration(idle.ms)) }}</span>
          </label>
          <p class="streamtrim-note streamclaim-idle-note" :class="{ 'is-err': !idle.ok }">
            <template v-if="!idle.ok">{{ idle.reason }}</template>
            <template v-else-if="allReleased">{{ t.streamGroups.claim.allReleasedNote(formatDuration(defaultIdle)) }}</template>
            <template v-else>
              {{ t.streamGroups.claim.defaultNote(formatDuration(defaultIdle)) }}
              <template v-if="releasedCount">{{ t.streamGroups.claim.releasedNote(releasedCount) }}</template>
            </template>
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
        <span>{{ t.streamGroups.form.claimFooter }}</span>
        <span class="bulk-cmd mono">{{ preview }}</span>
      </div>
      <span class="spacer" />
      <Btn :disabled="busy" @click="open = false">{{ t.common.cancel }}</Btn>
      <Btn variant="primary" :disabled="!canSubmit" :icon="busy ? 'loader' : undefined" @click="submit">
        <span class="num">{{ busy ? t.streamGroups.form.claiming : t.streamGroups.claim.submit(ids.length) }}</span>
      </Btn>
    </template>
  </Dlg>
</template>
