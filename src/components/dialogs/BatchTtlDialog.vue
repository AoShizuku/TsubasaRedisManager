<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import Btn from '@/components/ui/Btn.vue'
import Dlg from '@/components/ui/Dlg.vue'
import Icon from '@/components/ui/Icon.vue'
import MarkedText from '@/components/ui/MarkedText.vue'
import KeyScopePicker from './KeyScopePicker.vue'
import TtlModePicker from '@/components/keys/TtlModePicker.vue'
import { startBatchTtl } from '@/api/redis'
import { capabilityBlockedReason } from '@/lib/capabilities'
import { formatDateTime, formatSpan } from '@/lib/format'
import {
  newTtlDraft,
  ttlCommandFor,
  useTtlDraft,
  TTL_CONDITIONS,
  type TtlCondition,
} from '@/lib/ttl'
import { scopeAffected, scopeReady, scopeTaskArgs, type KeyScope } from '@/lib/keyScope'
import { useSessionsStore } from '@/stores/sessions'
import { useSettingsStore } from '@/stores/settings'
import { useTasksStore } from '@/stores/tasks'
import { useUiStore } from '@/stores/ui'
import type { BatchTtlTaskOptions } from '@/types/ipc'
import { t } from '@/i18n'

/**
 * 批量设置过期时间。
 *
 * 单 key 的 TTL 编辑是 popover（高频、低风险）；批量把这两个判据都反了过来，
 * 而且它的破坏是**延迟发生、不可见、不可撤销**的 —— 点下去界面什么都不变，
 * 一分钟后库空了。所以它是 modal，而且危险要在按钮上写出来。
 * 判据与全部规则见 doc/frontend/batch.md。
 */
const sessions = useSessionsStore()
const settings = useSettingsStore()
const tasks = useTasksStore()
const ui = useUiStore()

const target = computed(() => ui.batchTtlDialog)
const open = computed({
  get: () => !!target.value,
  set: (value: boolean) => {
    if (!value) ui.closeBatchTtl()
  },
})

const scope = ref<KeyScope>('pattern')
const pattern = ref('')
const draft = ref(newTtlDraft(null))
const condition = ref<TtlCondition | null>(null)
const busy = ref(false)
const estimating = ref(false)
/** 试算出的命中数。null = 还没算过，模式模式下数量因此是未知的。 */
const estimated = ref<number | null>(null)

const { seconds, absoluteMs, resultAt, problem, invalid, value } = useTtlDraft(draft)

/** 每次打开都从目标重置，避免残留上一次的输入。 */
watch(target, (next) => {
  if (!next) return
  scope.value = next.scope
  pattern.value = next.pattern
  draft.value = newTtlDraft(null)
  condition.value = null
  estimated.value = null
  busy.value = false
  estimating.value = false
})

/** 改了模式，上一次的试算数字就不再对应任何东西。 */
watch(pattern, () => {
  estimated.value = null
})

const session = computed(() =>
  target.value ? sessions.sessions.get(target.value.sessionId) ?? null : null,
)
const scopeLabel = computed(() =>
  session.value ? `${session.value.name} / db${session.value.db}` : '',
)

const selectedCount = computed(() => target.value?.keys.length ?? 0)

/** 显式列表的数量是确定的；模式的数量只有试算过才知道。不要编。 */
const affected = computed(() => scopeAffected(scope.value, selectedCount.value, estimated.value))

/* ── 条件 flag ────────────────────────────────────────── */

/**
 * 能力 expireConditions。unknown 算不算能用由后端注册表决定（这一项是「未知时禁用」），
 * 前端只认 usable；提示按后端给的 reason 措辞（capabilityBlockedReason）—— 判断依据只有后端知道，
 * 自己拼「该服务端是 Redis x」在 Valkey 上就是错的。见 doc/backend/capabilities.md。
 */
const conditionsCapability = computed(() => session.value?.capabilities.expireConditions ?? null)
const conditionsSupported = computed(() => conditionsCapability.value?.usable ?? false)
/** PERSIST 没有条件 flag，服务端不支持时也没有 —— 两种情况都整块禁用。 */
const conditionsUsable = computed(() => conditionsSupported.value && draft.value.mode !== 'persist')
const effectiveCondition = computed(() => (conditionsUsable.value ? condition.value : null))
const conditionHint = computed(() =>
  conditionsSupported.value ? null : capabilityBlockedReason(session.value?.capabilities, 'expireConditions'),
)

/* ── 危险 ─────────────────────────────────────────────── */

/**
 * 到期时刻落在「即将过期」阈值内时，这一批 key 马上就会消失。
 * 返回还剩多少秒，用来把话说全。
 */
const imminentIn = computed<number | null>(() => {
  if (draft.value.mode === 'persist' || invalid.value) return null
  const at = resultAt.value
  if (!at) return null
  const span = (at.getTime() - Date.now()) / 1000
  return span <= settings.state.ttlSoonThreshold ? span : null
})

const submitLabel = computed(() => {
  if (draft.value.mode === 'persist') return t.batch.ttl.persist
  const span = imminentIn.value
  if (span === null) return t.batch.ttl.submit
  return t.batch.ttl.submitImminent(affected.value, formatSpan(span))
})

const preview = computed(
  () =>
    ttlCommandFor(
      draft.value.mode,
      '<key>',
      seconds.value,
      absoluteMs.value,
      effectiveCondition.value,
    ).preview,
)

const scopeIsReady = computed(() => scopeReady(scope.value, selectedCount.value, pattern.value))
const canSubmit = computed(
  () => !busy.value && !invalid.value && scopeIsReady.value && !session.value?.readonly,
)

/**
 * 试算也要过后端那道校验（过去的绝对时刻会被拒），所以参数无效时它同样点不动。
 * 这也符合直觉：参数还不对，什么都不该发出去。
 */
const canEstimate = computed(
  () => !estimating.value && !invalid.value && pattern.value.trim().length > 0,
)

/* ── 执行 ─────────────────────────────────────────────── */

function optionsFor(dryRun: boolean): BatchTtlTaskOptions {
  return {
    ...scopeTaskArgs(scope.value, target.value?.keys ?? [], pattern.value),
    mode: draft.value.mode,
    value: value.value,
    condition: effectiveCondition.value,
    dryRun,
    count: settings.state.scanCount,
  }
}

/**
 * 试算走的是同一个任务、同一份参数，只是 dryRun —— 扫描路径完全相同。
 * 换一条路去数一遍就没意义了：试算的全部价值在于
 * 「试算出来的数字就是真会改的数字」。
 */
async function estimate() {
  const current = target.value
  // 只对模式试算 —— 显式列表的数量本来就是确定的
  if (!current || estimating.value || scope.value !== 'pattern' || !canEstimate.value) return
  estimating.value = true
  estimated.value = null
  try {
    const started = await startBatchTtl(current.sessionId, optionsFor(true))
    const summary = await tasks.watchSettled(started.taskId)
    estimated.value = summary.status === 'completed' ? summary.processed : null
    if (summary.status !== 'completed') ui.notify('warn', t.batch.dryRunIncomplete)
  } catch (error) {
    ui.notifyError(error, t.batch.dryRunFailed)
  } finally {
    estimating.value = false
  }
}

async function submit() {
  const current = target.value
  if (!current || !canSubmit.value) return
  busy.value = true
  try {
    const started = await startBatchTtl(current.sessionId, optionsFor(false))
    // 任务一启动就关对话框 —— 不要让一个 modal 在那里挂几分钟。
    // 进度归状态栏的任务条，结果归 toast。
    ui.closeBatchTtl()
    void report(started.taskId, current.sessionId)
  } catch (error) {
    ui.notifyError(error, t.batch.ttl.failed)
  } finally {
    busy.value = false
  }
}

/**
 * 报结果。**「未变更」必须说出来** —— 勾了 100 个看到「成功 87」会让人
 * 以为漏了 13 个，然后去翻日志找一个不存在的 bug。见 doc/backend/tasks.md「进度口径」。
 */
async function report(taskId: string, sessionId: string) {
  const summary = await tasks.watchSettled(taskId)
  if (summary.status === 'failed') {
    ui.notify('danger', t.batch.ttl.failed, summary.message)
  } else if (summary.status === 'cancelled') {
    ui.notify('warn', t.batch.ttl.stopped(summary.succeeded))
  } else {
    const unchanged = Math.max(0, summary.processed - summary.succeeded - summary.failed)
    const parts = [t.batch.ttl.doneSet(summary.succeeded)]
    if (unchanged > 0) parts.push(t.batch.ttl.doneUnchanged(unchanged))
    if (summary.failed > 0) parts.push(t.batch.ttl.doneFailed(summary.failed))
    // 任务摘要说的也是这几个数，标题里已经有了，不再挂成详情
    ui.notify(summary.failed > 0 ? 'danger' : 'ok', parts.join(' · '))
  }

  // 三种结局都要刷：停下之前改掉的是真改了，任务报错（比如连接中途断开）之前改掉的也是。
  // 打开着的标签页得刷新，否则 TTL chip 显示的是陈旧读数。
  // 只刷读数，不动标签状态 —— 「写入即转正」的判据是"你对**它**动过手"，
  // 批量是对一个范围动手，把碰巧开着的预览页转正会莫名其妙（doc/frontend/tabs.md「写入即转正」）。
  sessions.invalidateKeyspace(sessionId)
}
</script>

<template>
  <Dlg
    v-if="target"
    v-model:open="open"
    :title="t.batch.ttl.title"
    :description="scopeLabel"
    :width="520"
    :busy="busy"
  >
    <div class="form">
      <KeyScopePicker
        v-model:scope="scope"
        v-model:pattern="pattern"
        :selected-count="selectedCount"
        :estimated="estimated"
      >
        <template #pattern-action>
          <Btn
            size="sm"
            :icon="estimating ? 'loader' : 'search'"
            :disabled="scope !== 'pattern' || !canEstimate"
            :title="t.batch.ttl.dryRunTitle"
            @click="estimate"
          >
            {{ t.batch.dryRun }}
          </Btn>
        </template>
      </KeyScopePicker>

      <div class="form-sec">
        <div class="cap">{{ t.ttl.heading }}</div>
        <div class="pop-body" style="padding: 0">
          <TtlModePicker v-model="draft" />
        </div>
      </div>

      <div class="form-sec">
        <div class="cap">{{ t.ttl.condition.heading }}</div>

        <label class="pop-opt">
          <span
            class="radio"
            :class="{ on: condition === null }"
            @click="conditionsUsable && (condition = null)"
          />
          <span :class="{ muted: !conditionsUsable }">{{ t.ttl.condition.always }}</span>
        </label>

        <label v-for="item in TTL_CONDITIONS" :key="item.value" class="pop-opt">
          <span
            class="radio"
            :class="{ on: condition === item.value }"
            @click="conditionsUsable && (condition = item.value)"
          />
          <span :class="{ muted: !conditionsUsable }">{{ t.ttl.condition[item.value] }}</span>
          <span class="spacer" />
          <span class="muted mono" style="font-size: var(--fs-10)">{{ item.flag }}</span>
        </label>

        <!-- 能力不足要在界面上说，不要等用户点下去才报错（与编解码器矩阵置灰未实现项同一条规矩，见 doc/backend/codec.md「归属切分」） -->
        <p v-if="conditionHint" class="field-hint" style="grid-column: auto; margin-top: 6px">
          {{ conditionHint }}
        </p>
        <p
          v-else-if="draft.mode === 'persist'"
          class="field-hint"
          style="grid-column: auto; margin-top: 6px"
        >
          {{ t.ttl.condition.none('PERSIST') }}
        </p>
      </div>
    </div>

    <template #footer>
      <div class="bulk-note">
        <!-- 过去的绝对时刻 = 立即删除。硬拦，并且把话说明白。 -->
        <template v-if="invalid && draft.mode === 'absolute'">
          <span class="bulk-danger">
            {{ t.batch.ttl.pastMeansDelete(problem ?? '', affected) }}
          </span>
        </template>
        <template v-else-if="invalid">
          <span class="bulk-danger">{{ problem }}</span>
        </template>
        <template v-else-if="draft.mode === 'persist'">
          <span>{{ t.batch.ttl.willPersist(affected) }}</span>
        </template>
        <template v-else-if="resultAt">
          <span :class="{ 'bulk-danger': imminentIn !== null }">
            <Icon v-if="imminentIn !== null" name="alert-triangle" :size="12" />
            <MarkedText :text="t.batch.ttl.willExpire(affected, formatDateTime(resultAt))" bold-class="num" />
          </span>
        </template>
        <span class="bulk-cmd mono">{{ preview }}</span>
      </div>

      <span class="spacer" />
      <Btn :disabled="busy" @click="ui.closeBatchTtl()">{{ t.common.cancel }}</Btn>
      <Btn
        :variant="imminentIn !== null ? 'dangerSolid' : 'primary'"
        :disabled="!canSubmit"
        @click="submit"
      >
        {{ submitLabel }}
      </Btn>
    </template>
  </Dlg>
</template>
