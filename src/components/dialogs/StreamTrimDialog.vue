<script setup lang="ts">
import { keyLabel, isBinaryKey, type KeyId } from '@/lib/redisKey'
import { computed, onMounted, ref } from 'vue'
import Dlg from '@/components/ui/Dlg.vue'
import Btn from '@/components/ui/Btn.vue'
import Cbx from '@/components/ui/Cbx.vue'
import Icon from '@/components/ui/Icon.vue'
import StreamRefPolicyPicker from './StreamRefPolicyPicker.vue'
import { getStreamEntries, trimStream } from '@/api/redis'
import { toFault } from '@/api/invoke'
import { capabilityBlockedReason } from '@/lib/capabilities'
import { markedParts, splitAtInput } from '@/lib/inlineMarks'
import { entryRefPolicies, estimateMaxLenTrim, parseMaxLen, parseMinId } from '@/lib/streamWrite'
import { useSessionsStore } from '@/stores/sessions'
import { t } from '@/i18n'
import type { StreamRefPolicy, StreamTrimStrategy } from '@/types/ipc'

/**
 * Stream「裁剪…」（XTRIM）。
 *
 * 由父组件 `v-if` 挂载，关窗只发 `close`；成功发 `trimmed(删除数)`，刷新与通知归父组件。
 * 对话框本身就是确认，不再叠一层；按钮写明后果。默认精确（不带运算符，`=` 要 6.2+）：界面上的裁剪要可预期。
 * 试算只是提示：MAXLEN 按打开时刷新的长度算，MINID 不给数字（只能逐条读整个区间）。
 * 结果以返回的删除数为准。能力 streamRefPolicy 可用时多一组引用策略（默认 keepRef，与不带策略相同）。
 * 见 doc/frontend/stream-viewer.md「裁剪」。
 */
const props = defineProps<{
  sessionId: string
  keyName: KeyId
  /** 已加载范围内最早的 ID，作 MINID 的参照；没有就不显示 */
  earliestLoadedId: string | null
  /** 消费组警告（有待确认消息，或消费组读取失败）；保留引用时（含不能选策略时）醒目显示 */
  pendingWarning: string | null
}>()
const emit = defineEmits<{ close: []; trimmed: [deleted: number] }>()

const sessions = useSessionsStore()
const session = computed(() => sessions.sessions.get(props.sessionId))
const scopeLabel = computed(() => (session.value ? `${session.value.name} / db${session.value.db}` : ''))

const busy = ref(false)
const open = computed({ get: () => true, set: value => { if (!value && !busy.value) emit('close') } })
const strategy = ref<StreamTrimStrategy>('maxLen')
const maxLen = ref('')
const minId = ref('')
const approximate = ref(false)
const error = ref('')

/** 打开时刷新的长度（XLEN）。null = 读取中或读取失败。 */
const length = ref<number | null>(null)
const lengthError = ref('')
onMounted(async () => {
  try {
    const page = await getStreamEntries(props.sessionId, props.keyName, '+', '+', 1, false)
    length.value = page.total
    if (maxLen.value === '') maxLen.value = String(page.total)
  } catch (cause) {
    lengthError.value = toFault(cause).text
  }
})

/** MINID 要 Redis 6.2（能力 xtrimMinId）；不可用时选项置灰，原因原样用后端的 reason。 */
const minIdBlocked = computed(() => capabilityBlockedReason(session.value?.capabilities, 'xtrimMinId'))
/** 引用策略要 Redis 8.2（能力 streamRefPolicy）；不可用时不发策略，原因原样写在策略那一节。 */
const policyBlocked = computed(() => capabilityBlockedReason(session.value?.capabilities, 'streamRefPolicy'))
/** 默认 keepRef：与不带策略的 XTRIM 相同，有没有这项能力，默认裁出来的结果都一样。 */
const policy = ref<StreamRefPolicy>('keepRef')
/** 实际发出去的策略。不可用时不带：能力在运行时降级后，已选的值不能再发出去。 */
const sentPolicy = computed(() => (policyBlocked.value ? null : policy.value))
/** 悬空只在保留引用时发生；选了别的策略，警告就不成立了。 */
const showWarning = computed(() => !!props.pendingWarning && (sentPolicy.value === null || sentPolicy.value === 'keepRef'))
const refPolicies = computed(entryRefPolicies)
/** 两种方式的句子，中间是输入框 */
const maxLenSentence = computed(() => splitAtInput(t.stream.trim.maxLen.sentence))
const minIdSentence = computed(() => splitAtInput(t.stream.trim.minId.sentence))

const parsedMaxLen = computed(() => parseMaxLen(maxLen.value))
const parsedMinId = computed(() => parseMinId(minId.value))
const threshold = computed(() => {
  if (strategy.value === 'maxLen') return parsedMaxLen.value.ok ? String(parsedMaxLen.value.value) : null
  if (minIdBlocked.value) return null
  return parsedMinId.value.ok ? parsedMinId.value.value : null
})
/**
 * 只有 MAXLEN 且长度已知时才有数字。`acked` 跳过还有引用的条目，和近似模式一样只能给上限。
 */
const estimate = computed(() =>
  strategy.value === 'maxLen' && parsedMaxLen.value.ok && length.value !== null
    ? estimateMaxLenTrim(length.value, parsedMaxLen.value.value, approximate.value || sentPolicy.value === 'acked')
    : null,
)
const canSubmit = computed(() => !busy.value && threshold.value !== null)

const submitLabel = computed(() => {
  const labels = t.stream.trim.submit
  if (strategy.value === 'minId') return labels.minId
  const current = estimate.value
  if (!current) return labels.maxLen
  if (current.count === 0) return approximate.value ? labels.likelyNothing : labels.nothing
  return current.upperBound ? labels.oldestUpTo(current.count) : labels.oldest(current.count)
})
/**
 * 精确模式不写 `=`：后端也不发（`=` 与 MINID 同在 6.2 加入，老版本不认）；策略写在阈值之后。
 * 预览与实际命令一致。
 */
const preview = computed(() => {
  const argument = strategy.value === 'maxLen' ? 'MAXLEN' : 'MINID'
  const tail = sentPolicy.value ? ` ${sentPolicy.value.toUpperCase()}` : ''
  return `XTRIM <key> ${argument}${approximate.value ? ' ~' : ''} ${threshold.value ?? '…'}${tail}`
})

function selectMinId() {
  if (!minIdBlocked.value) strategy.value = 'minId'
}

async function submit() {
  const value = threshold.value
  if (!canSubmit.value || value === null) return
  busy.value = true
  error.value = ''
  try {
    const deleted = await trimStream(
      props.sessionId,
      props.keyName,
      strategy.value,
      value,
      approximate.value,
      sentPolicy.value,
    )
    emit('trimmed', deleted)
  } catch (cause) {
    error.value = toFault(cause).text
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <Dlg v-model:open="open" :title="t.stream.trim.title" :description="scopeLabel" :width="520" :busy="busy">
    <div class="form">
      <div v-if="showWarning" class="banner banner-warn" style="margin-bottom: 14px" role="alert">
        <Icon name="alert-triangle" :size="16" />
        <span>
          {{ policyBlocked ? pendingWarning : t.stream.trim.warning(pendingWarning ?? '', t.stream.refPolicy.delRef.label) }}
        </span>
      </div>

      <fieldset class="keywrite-fieldset" :disabled="busy">
        <div class="form-sec">
          <div class="cap">{{ t.stream.target }}</div>
          <div class="field">
            <label>Key</label>
            <div class="field-ctl">
              <span class="keywrite-key mono selectable">{{ keyLabel(keyName) }}</span>
              <span v-if="isBinaryKey(keyName)" class="key-bin">{{ t.common.binary }}</span>
            </div>
          </div>
          <div class="field">
            <label>{{ t.stream.trim.length }}</label>
            <div class="field-ctl">
              <span v-if="length !== null" class="num">{{ t.stream.entryCount(length) }}</span>
              <span v-else-if="lengthError" class="streamtrim-err">{{ t.common.withDetail(t.stream.trim.lengthFailed, lengthError) }}</span>
              <span v-else class="muted"><Icon name="loader" :size="12" /> {{ t.stream.trim.lengthLoading }}</span>
            </div>
          </div>
        </div>

        <div class="form-sec">
          <div class="cap">{{ t.stream.trim.strategy }}</div>

          <label class="pop-opt">
            <button type="button" class="radio" :class="{ on: strategy === 'maxLen' }" :aria-pressed="strategy === 'maxLen'" :aria-label="t.stream.trim.maxLen.label" @click="strategy = 'maxLen'" />
            <span>{{ maxLenSentence.before }}</span>
            <input
              v-model="maxLen"
              class="input num w-120"
              inputmode="numeric"
              :aria-label="t.stream.trim.maxLen.input"
              @focus="strategy = 'maxLen'"
              @input="error = ''"
            />
            <span v-if="maxLenSentence.after">{{ maxLenSentence.after }}</span>
          </label>
          <p v-if="strategy === 'maxLen'" class="streamtrim-note" :class="{ 'is-err': !parsedMaxLen.ok }">
            <template v-if="!parsedMaxLen.ok">{{ parsedMaxLen.reason }}</template>
            <template v-else-if="estimate && estimate.count === 0">{{ t.stream.trim.nothingToDelete }}</template>
            <template v-else-if="estimate">
              <template
                v-for="(part, i) in markedParts(t.stream.trim.willDelete(estimate.count, estimate.upperBound, sentPolicy === 'acked'))"
                :key="i"
              ><b v-if="part.mark" class="num">{{ part.text }}</b><template v-else>{{ part.text }}</template></template>
            </template>
            <template v-else>{{ t.stream.trim.lengthUnknown }}</template>
          </p>

          <label class="pop-opt">
            <button
              type="button"
              class="radio"
              :class="{ on: strategy === 'minId' }"
              :aria-pressed="strategy === 'minId'"
              :aria-label="t.stream.trim.minId.label"
              :disabled="!!minIdBlocked"
              @click="selectMinId"
            />
            <span :class="{ muted: !!minIdBlocked }">{{ minIdSentence.before }}</span>
            <input
              v-model="minId"
              class="input mono num grow"
              spellcheck="false"
              :placeholder="t.stream.trim.minId.placeholder"
              :aria-label="t.stream.trim.minId.input"
              :disabled="!!minIdBlocked"
              @focus="selectMinId"
              @input="error = ''"
            />
            <span v-if="minIdSentence.after" :class="{ muted: !!minIdBlocked }">{{ minIdSentence.after }}</span>
          </label>
          <p v-if="minIdBlocked" class="streamtrim-note">{{ minIdBlocked }}</p>
          <p v-else-if="strategy === 'minId'" class="streamtrim-note" :class="{ 'is-err': minId.trim() !== '' && !parsedMinId.ok }">
            <template v-if="minId.trim() !== '' && !parsedMinId.ok">{{ parsedMinId.reason }}</template>
            <template v-else>
              {{ t.stream.trim.minIdNote }}
              <template v-if="earliestLoadedId">
                <template v-for="(part, i) in markedParts(t.stream.trim.earliestLoaded(earliestLoadedId))" :key="i"
                ><span v-if="part.mark" class="mono">{{ part.text }}</span><template v-else>{{ part.text }}</template></template>
              </template>
            </template>
          </p>
        </div>

        <div class="form-sec">
          <div class="cap">{{ t.stream.refsSection }}</div>
          <p v-if="policyBlocked" class="streamtrim-note streamclaim-idle-note">{{ policyBlocked }}</p>
          <StreamRefPolicyPicker v-else v-model="policy" :options="refPolicies" />
        </div>

        <div class="form-sec">
          <div class="cap">{{ t.stream.trim.precision }}</div>
          <label class="pop-opt">
            <Cbx v-model="approximate" />
            <span><template v-for="(part, i) in markedParts(t.stream.trim.approximate)" :key="i"><span v-if="part.mark" class="mono">{{ part.text }}</span><template v-else>{{ part.text }}</template></template></span>
          </label>
          <p class="streamtrim-note">
            {{ approximate ? t.stream.trim.approximateNote : t.stream.trim.exactNote }}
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
        <span class="bulk-danger">
          <Icon name="alert-triangle" :size="12" />
          {{ t.stream.trim.footer }}
        </span>
        <span class="bulk-cmd mono">{{ preview }}</span>
      </div>
      <span class="spacer" />
      <Btn :disabled="busy" @click="open = false">{{ t.common.cancel }}</Btn>
      <!-- 整句包一个 .num：.btn 是 flex，把数字单独拆成一个子元素会被 gap 撑开 -->
      <Btn variant="dangerSolid" :disabled="!canSubmit" :icon="busy ? 'loader' : undefined" @click="submit">
        <span class="num">{{ busy ? t.common.processing : submitLabel }}</span>
      </Btn>
    </template>
  </Dlg>
</template>
