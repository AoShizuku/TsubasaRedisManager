<script setup lang="ts">
import { keyLabel, isBinaryKey, type KeyId } from '@/lib/redisKey'
import { computed, ref } from 'vue'
import Btn from '@/components/ui/Btn.vue'
import Dlg from '@/components/ui/Dlg.vue'
import Icon from '@/components/ui/Icon.vue'
import TtlModePicker from '@/components/keys/TtlModePicker.vue'
import { setHashFieldTtl } from '@/api/redis'
import { formatCount, formatDateTime, formatSpan } from '@/lib/format'
import { MAX_FIELD_EXPIRY_UNIX } from '@/lib/hashFieldTtl'
import {
  hashFieldTtlCommandFor,
  newTtlDraft,
  useTtlDraft,
  TTL_CONDITIONS,
  type TtlCondition,
  type TtlMode,
} from '@/lib/ttl'
import { useSessionsStore } from '@/stores/sessions'
import { useSettingsStore } from '@/stores/settings'
import type { HashFieldTtlOutcome } from '@/types/ipc'

/**
 * 给勾选的 Hash 字段批量设置 / 移除过期时间（HEXPIRE / HEXPIREAT / HPERSIST）。
 *
 * 与 key 级的批量 TTL 同一套判据（doc/frontend/batch.md「批量不是 for 循环」）：
 * 是 modal、有条件 flag、危险写在按钮上。不同的是范围 —— 只限已勾选的已加载字段，
 * 一次请求同步做完，不起任务。按模式改整个 Hash 不在这里，见 doc/backlog.md。
 *
 * 由父组件 `v-if` 挂载；关窗只发 `close`，成功发 `applied`，失败发 `failed`，刷新与通知归父组件。
 * 失败也要交出去：后端每 1000 个字段一块，中途失败时前面的块已经生效，表格读数必须刷新。
 */
const props = defineProps<{
  sessionId: string
  keyName: KeyId
  /** 勾中的字段：`label` 只进命令预览，`base64` 是发给后端的原始字节 */
  fields: ReadonlyArray<{ label: string; base64: string }>
}>()
const emit = defineEmits<{
  close: []
  applied: [outcomes: HashFieldTtlOutcome[], mode: TtlMode]
  failed: [cause: unknown]
}>()

const sessions = useSessionsStore()
const settings = useSettingsStore()

const session = computed(() => sessions.sessions.get(props.sessionId))
const scopeLabel = computed(() => (session.value ? `${session.value.name} / db${session.value.db}` : ''))

const busy = ref(false)
const open = computed({ get: () => true, set: (value) => { if (!value && !busy.value) emit('close') } })
const error = ref('')

const draft = ref(newTtlDraft(null))
const condition = ref<TtlCondition | null>(null)
const { seconds, absoluteMs, resultAt, problem, invalid, problemNow, value } = useTtlDraft(draft, {
  maxUnix: MAX_FIELD_EXPIRY_UNIX,
})

/**
 * HEXPIRE 从一开始就带 NX / XX / GT / LT，所以条件只跟着模式走，不另看能力：
 * 整个入口本来就只在 hashFieldTtl 可用时出现。HPERSIST 没有条件参数。
 */
const conditionsUsable = computed(() => draft.value.mode !== 'persist')
const effectiveCondition = computed(() => (conditionsUsable.value ? condition.value : null))

/** 绝对时刻已在过去（等于立即删除），文案要把后果说全；上限超出等别的问题只报问题本身 */
const pastAbsolute = computed(
  () => draft.value.mode === 'absolute' && !(absoluteMs.value > Date.now()),
)

const countLabel = computed(() => `${formatCount(props.fields.length)} 个字段`)

/** 到期时刻落在「即将过期」阈值内：这批字段马上就会消失，返回还剩多少秒。 */
const imminentIn = computed<number | null>(() => {
  if (draft.value.mode === 'persist' || invalid.value) return null
  const at = resultAt.value
  if (!at) return null
  const span = (at.getTime() - Date.now()) / 1000
  return span <= settings.state.ttlSoonThreshold ? span : null
})

const submitLabel = computed(() => {
  if (busy.value) return '处理中…'
  if (draft.value.mode === 'persist') return '移除过期时间'
  const span = imminentIn.value
  if (span === null) return '设置过期时间'
  return `设置过期时间（${countLabel.value}将在 ${formatSpan(span)}内消失）`
})

const preview = computed(
  () =>
    hashFieldTtlCommandFor(
      draft.value.mode,
      keyLabel(props.keyName),
      props.fields.map((field) => field.label),
      seconds.value,
      absoluteMs.value,
      effectiveCondition.value,
    ).preview,
)

const canSubmit = computed(
  () => !busy.value && !invalid.value && props.fields.length > 0 && !session.value?.readonly,
)

async function submit() {
  if (!canSubmit.value) return
  // invalid 里的 Date.now() 不是响应式的：对话框开着不动时绝对时刻可能已经滑到过去
  const late = problemNow()
  if (late) {
    error.value = late
    return
  }
  busy.value = true
  error.value = ''
  const mode = draft.value.mode
  try {
    const outcomes = await setHashFieldTtl(
      props.sessionId,
      props.keyName,
      props.fields.map((field) => field.base64),
      mode,
      value.value,
      effectiveCondition.value,
    )
    emit('applied', outcomes, mode)
  } catch (cause) {
    emit('failed', cause)
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <Dlg v-model:open="open" title="设置字段过期时间" :description="scopeLabel" :width="520" :busy="busy">
    <div class="form">
      <fieldset class="keywrite-fieldset" :disabled="busy">
        <div class="form-sec">
          <div class="cap">范围</div>
          <div class="field">
            <label>Key</label>
            <div class="field-ctl">
              <span class="keywrite-key mono selectable">{{ keyLabel(keyName) }}</span>
              <span v-if="isBinaryKey(keyName)" class="key-bin">二进制</span>
            </div>
          </div>
          <div class="field">
            <label>字段</label>
            <div class="field-ctl">
              <!-- 勾的只可能是已加载的行，说出来 -->
              <span class="num">已勾选 {{ countLabel }}</span>
              <span class="muted" style="font-size: var(--fs-11)">仅限已加载的字段</span>
            </div>
          </div>
        </div>

        <div class="form-sec">
          <div class="cap">过期时间</div>
          <div class="pop-body" style="padding: 0">
            <TtlModePicker v-model="draft" hide-command-hints />
          </div>
        </div>

        <div class="form-sec">
          <div class="cap">条件</div>

          <label class="pop-opt">
            <span class="radio" :class="{ on: condition === null }" @click="conditionsUsable && (condition = null)" />
            <span :class="{ muted: !conditionsUsable }">总是设置</span>
          </label>

          <label v-for="item in TTL_CONDITIONS" :key="item.value" class="pop-opt">
            <span
              class="radio"
              :class="{ on: condition === item.value }"
              @click="conditionsUsable && (condition = item.value)"
            />
            <span :class="{ muted: !conditionsUsable }">{{ item.label }}</span>
            <span class="spacer" />
            <span class="muted mono" style="font-size: var(--fs-10)">{{ item.flag }}</span>
          </label>

          <p v-if="!conditionsUsable" class="field-hint" style="grid-column: auto; margin-top: 6px">
            HPERSIST 没有条件参数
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
        <!-- 过去的绝对时刻 = 立即删除。硬拦，并且把话说明白。 -->
        <template v-if="invalid && pastAbsolute">
          <span class="bulk-danger">{{ problem }} —— 这等于立即删除{{ countLabel }}</span>
        </template>
        <template v-else-if="invalid">
          <span class="bulk-danger">{{ problem }}</span>
        </template>
        <template v-else-if="draft.mode === 'persist'">
          <span>{{ countLabel }}将不再过期</span>
        </template>
        <template v-else-if="resultAt">
          <span :class="{ 'bulk-danger': imminentIn !== null }">
            <Icon v-if="imminentIn !== null" name="alert-triangle" :size="12" />
            {{ countLabel }}将于 <b class="num">{{ formatDateTime(resultAt) }}</b> 过期
          </span>
        </template>
        <span class="bulk-cmd mono">{{ preview }}</span>
      </div>

      <span class="spacer" />
      <Btn :disabled="busy" @click="open = false">取消</Btn>
      <Btn
        :variant="imminentIn !== null ? 'dangerSolid' : 'primary'"
        :disabled="!canSubmit"
        :icon="busy ? 'loader' : undefined"
        @click="submit"
      >
        <span class="num">{{ submitLabel }}</span>
      </Btn>
    </template>
  </Dlg>
</template>
