<script setup lang="ts">
import { keyLabel, isBinaryKey, type KeyId } from '@/lib/redisKey'
import { computed, ref } from 'vue'
import Dlg from '@/components/ui/Dlg.vue'
import Btn from '@/components/ui/Btn.vue'
import Icon from '@/components/ui/Icon.vue'
import { nackStreamPending } from '@/api/redis'
import { toFault, type AppFault } from '@/api/invoke'
import { t } from '@/i18n'
import { base64Of, textOf } from '@/lib/redisText'
import { NACK_MODES, REJECTED_BEFORE_PEL_WRITE } from '@/lib/streamGroups'
import { useSessionsStore } from '@/stores/sessions'
import type { RedisText, StreamNackMode, StreamPendingEntry } from '@/types/ipc'

/**
 * 释放勾选的待确认消息（XNACK）：放回组的 PEL、清掉持有者，投递次数按模式改。
 *
 * 由父组件 `v-if` 挂载，关窗只发 `close`；成功发 `released(放回的条数, 模式)`，重读与通知归父组件。
 * 失败发 `failed(fault)`。只有发命令之前就被拒的（什么都没发生）把错误写在对话框里、留着重试；
 * 其余可能已经释放了一部分，重复释放不是无害的，由父组件关窗、通知并重读。见 doc/frontend/stream-viewer.md「释放」。
 */
const props = defineProps<{
  sessionId: string
  keyName: KeyId
  groupName: RedisText
  /** 勾选的行，按表里的顺序 */
  entries: StreamPendingEntry[]
}>()
const emit = defineEmits<{ close: []; released: [count: number, mode: StreamNackMode]; failed: [fault: AppFault] }>()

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
  return ids.value.length > 5 ? t.streamGroups.idsPreview(head, ids.value.length - 5) : head
})

/** 默认「计为一次失败」：三者里唯一不改投递次数的。 */
const mode = ref<StreamNackMode>('fail')
const fatal = computed(() => mode.value === 'fatal')

const preview = computed(
  () =>
    `XNACK <key> ${textOf(props.groupName)} ${mode.value.toUpperCase()} IDS ${ids.value.length} ${t.streamGroups.command.ids(ids.value.length)}`,
)

function pick(value: StreamNackMode) {
  mode.value = value
  error.value = ''
}

async function submit() {
  if (busy.value || !ids.value.length) return
  const chosen = mode.value
  busy.value = true
  error.value = ''
  try {
    const released = await nackStreamPending(props.sessionId, props.keyName, base64Of(props.groupName), ids.value, chosen)
    emit('released', released, chosen)
  } catch (cause) {
    const fault = toFault(cause)
    if (REJECTED_BEFORE_PEL_WRITE.has(fault.code)) error.value = fault.text
    emit('failed', fault)
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <Dlg v-model:open="open" :title="t.streamGroups.nack.title" :description="scopeLabel" :width="540" :busy="busy">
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
          <div class="cap">{{ t.streamGroups.nack.mode }}</div>
          <template v-for="option in NACK_MODES" :key="option.value">
            <label class="pop-opt">
              <button
                type="button"
                class="radio"
                :class="{ on: mode === option.value }"
                :aria-pressed="mode === option.value"
                :aria-label="option.label()"
                @click="pick(option.value)"
              />
              <span :class="{ 'streamnack-fatal': option.value === 'fatal' }">{{ option.label() }}</span>
            </label>
            <p class="streamtrim-note">{{ option.effect() }}</p>
          </template>
        </div>

        <div class="form-sec">
          <div class="cap">{{ t.streamGroups.nack.always }}</div>
          <p class="streamgroup-effect">{{ t.streamGroups.nack.alwaysOwner }}</p>
          <p class="streamgroup-effect">{{ t.streamGroups.nack.alwaysClaimable }}</p>
          <p class="streamgroup-effect">{{ t.streamGroups.nack.alwaysHead }}</p>
          <p class="streamgroup-effect">{{ t.streamGroups.nack.alwaysKept }}</p>
        </div>
      </fieldset>

      <div v-if="error" class="banner banner-danger selectable" style="margin-top: 14px" role="alert">
        <Icon name="alert-triangle" :size="16" />
        <span>{{ error }}</span>
      </div>
    </div>

    <template #footer>
      <div class="bulk-note">
        <span>{{ t.streamGroups.nack.footer }}</span>
        <span class="bulk-cmd mono">{{ preview }}</span>
      </div>
      <span class="spacer" />
      <Btn :disabled="busy" @click="open = false">{{ t.common.cancel }}</Btn>
      <Btn
        :variant="fatal ? 'dangerSolid' : 'primary'"
        :disabled="busy || !ids.length"
        :icon="busy ? 'loader' : undefined"
        @click="submit"
      >
        <span class="num">
          {{ busy ? t.streamGroups.nack.releasing : fatal ? t.streamGroups.nack.submitFatal(ids.length) : t.streamGroups.nack.submit(ids.length) }}
        </span>
      </Btn>
    </template>
  </Dlg>
</template>
