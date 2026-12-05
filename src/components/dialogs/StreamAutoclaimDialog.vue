<script setup lang="ts">
import { keyLabel, isBinaryKey, type KeyId } from '@/lib/redisKey'
import { computed, ref, watch } from 'vue'
import Dlg from '@/components/ui/Dlg.vue'
import Btn from '@/components/ui/Btn.vue'
import Icon from '@/components/ui/Icon.vue'
import StreamConsumerPicker from './StreamConsumerPicker.vue'
import StreamGroupsMarkup from './StreamGroupsMarkup.vue'
import { autoclaimStreamPending } from '@/api/redis'
import { toFault } from '@/api/invoke'
import { t } from '@/i18n'
import { base64Of, textOf } from '@/lib/redisText'
import {
  AUTOCLAIM_DONE,
  IDLE_UNITS,
  parseAutoclaimLimit,
  parseMinIdle,
  type ConsumerTarget,
} from '@/lib/streamGroups'
import { useSessionsStore } from '@/stores/sessions'
import type { RedisText, StreamConsumer } from '@/types/ipc'

/**
 * 批量认领闲置消息（XAUTOCLAIM … JUSTID）：按闲置时间扫整个组的 PEL，不看勾选。
 *
 * 由父组件 `v-if` 挂载，关窗只发 `close`。一次执行后对话框不关：结果写在这里，没扫完时给「继续」
 * 从后端回的 `next` 接着做；每次成功发 `done`，重读归父组件。失败写在对话框里，同时发 `failed(code)`：
 * 可能已经认领了一部分，父组件据此决定要不要重读。见 doc/frontend/stream-viewer.md「批量认领闲置消息」。
 */
const props = defineProps<{
  sessionId: string
  keyName: KeyId
  groupName: RedisText
  consumers: StreamConsumer[]
  /** 消费者列表的读取状态，见 StreamConsumerPicker */
  consumersStatus: 'loading' | 'ok' | 'error'
}>()
const emit = defineEmits<{ close: []; done: []; failed: [code: string] }>()

const sessions = useSessionsStore()
const session = computed(() => sessions.sessions.get(props.sessionId))
const scopeLabel = computed(() => (session.value ? `${session.value.name} / db${session.value.db}` : ''))

const busy = ref(false)
const open = computed({ get: () => true, set: value => { if (!value && !busy.value) emit('close') } })
const error = ref('')

const target = ref<ConsumerTarget | null>(null)

/** 最小闲置时间必填：填 0 会把正在被处理的消息也抢过来，要用户自己写出来。 */
const idleText = ref('')
const idleUnit = ref<number>(IDLE_UNITS[1].value)
const idle = computed(() => parseMinIdle(idleText.value, idleUnit.value))
const limitText = ref('1000')
const limit = computed(() => parseAutoclaimLimit(limitText.value))

/**
 * 这一轮扫描的进度：从哪里接着扫，以及到目前为止的累计。改了目标或最小闲置时间就从头算——
 * 「继续」的意思是同一个条件接着扫，换了条件就是另一次扫描。
 */
const cursor = ref(AUTOCLAIM_DONE)
const claimedTotal = ref(0)
const deletedTotal = ref(0)
const runs = ref(0)
const started = computed(() => runs.value > 0)
const finished = computed(() => started.value && cursor.value === AUTOCLAIM_DONE)

function restart() {
  cursor.value = AUTOCLAIM_DONE
  claimedTotal.value = 0
  deletedTotal.value = 0
  runs.value = 0
}

watch([() => target.value?.base64, () => (idle.value.ok ? idle.value.ms : null)], () => {
  restart()
  error.value = ''
})

const canSubmit = computed(() => !busy.value && target.value !== null && idle.value.ok && limit.value.ok)

const preview = computed(() => {
  const consumer = target.value ? target.value.label : t.streamGroups.command.consumer
  const minIdle = idle.value.ok ? String(idle.value.ms) : '…'
  const command = `XAUTOCLAIM <key> ${textOf(props.groupName)} ${consumer} ${minIdle} ${cursor.value} COUNT 100 JUSTID`
  return limit.value.ok
    ? t.streamGroups.autoclaim.loop(command, limit.value.value)
    : t.streamGroups.autoclaim.loopUnknown(command)
})

async function submit() {
  const consumer = target.value
  const minIdle = idle.value
  const max = limit.value
  if (!canSubmit.value || !consumer || !minIdle.ok || !max.ok) return
  // 扫完之后再点是从头再扫一遍：这期间又有消息闲置够久了
  if (finished.value) restart()
  busy.value = true
  error.value = ''
  try {
    const result = await autoclaimStreamPending(
      props.sessionId,
      props.keyName,
      base64Of(props.groupName),
      consumer.base64,
      minIdle.ms,
      cursor.value,
      max.value,
    )
    claimedTotal.value += result.claimed.length
    deletedTotal.value += result.deleted.length
    cursor.value = result.next
    runs.value += 1
    emit('done')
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
  <Dlg v-model:open="open" :title="t.streamGroups.autoclaim.title" :description="scopeLabel" :width="560" :busy="busy">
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
            <span class="field-hint">{{ t.streamGroups.autoclaim.groupHint }}</span>
          </div>
        </div>

        <div class="form-sec">
          <div class="cap">{{ t.streamGroups.form.claimTo }}</div>
          <StreamConsumerPicker v-model="target" :consumers="consumers" :status="consumersStatus" />
        </div>

        <div class="form-sec">
          <div class="cap">{{ t.streamGroups.autoclaim.conditions }}</div>
          <label class="pop-opt">
            <StreamGroupsMarkup :text="t.streamGroups.autoclaim.minIdleRow">
              <template #input>
                <input
                  v-model="idleText"
                  class="input num w-64"
                  inputmode="numeric"
                  :placeholder="t.streamGroups.autoclaim.required"
                  :aria-label="t.streamGroups.autoclaim.minIdle"
                />
                <span class="select">
                  <select v-model.number="idleUnit" class="input w-64" :aria-label="t.streamGroups.autoclaim.idleUnit">
                    <option v-for="unit in IDLE_UNITS" :key="unit.value" :value="unit.value">{{ unit.label() }}</option>
                  </select>
                  <span class="caret"><Icon name="chevron-down" :size="12" /></span>
                </span>
              </template>
            </StreamGroupsMarkup>
          </label>
          <p class="streamtrim-note streamclaim-idle-note" :class="{ 'is-err': idleText.trim() !== '' && !idle.ok }">
            <template v-if="idleText.trim() !== '' && !idle.ok">{{ idle.reason }}</template>
            <template v-else-if="idle.ok && idle.ms === 0">{{ t.streamGroups.autoclaim.zeroNote }}</template>
            <template v-else>{{ t.streamGroups.autoclaim.idleNote }}</template>
          </p>
          <label class="pop-opt">
            <StreamGroupsMarkup :text="t.streamGroups.autoclaim.limitRow">
              <template #input>
                <input
                  v-model="limitText"
                  class="input num w-64"
                  inputmode="numeric"
                  :aria-label="t.streamGroups.autoclaim.limit"
                />
              </template>
            </StreamGroupsMarkup>
          </label>
          <p v-if="!limit.ok" class="streamtrim-note streamclaim-idle-note is-err">{{ limit.reason }}</p>
        </div>
      </fieldset>

      <!-- 结果：累计这一轮扫描（同一个条件下的「继续」）认领了多少 -->
      <div v-if="started" class="banner selectable" :class="finished ? 'banner-ok' : 'banner-info'" style="margin-top: 14px">
        <Icon :name="finished ? 'circle-check' : 'info'" :size="16" />
        <span class="streamautoclaim-result">
          <span class="num">{{ t.streamGroups.autoclaim.claimed(claimedTotal) }}</span>
          <span v-if="deletedTotal > 0" class="num">{{ t.streamGroups.autoclaim.cleaned(deletedTotal) }}</span>
          <span v-if="finished">{{ t.streamGroups.autoclaim.finished }}</span>
          <span v-else><StreamGroupsMarkup :text="t.streamGroups.autoclaim.unfinished(cursor)" /></span>
        </span>
      </div>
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
      <Btn :disabled="busy" @click="open = false">{{ started ? t.common.close : t.common.cancel }}</Btn>
      <Btn variant="primary" :disabled="!canSubmit" :icon="busy ? 'loader' : undefined" @click="submit">
        {{
          busy
            ? t.streamGroups.form.claiming
            : finished
              ? t.streamGroups.autoclaim.rescan
              : started
                ? t.common.continue
                : t.streamGroups.autoclaim.submit
        }}
      </Btn>
    </template>
  </Dlg>
</template>
