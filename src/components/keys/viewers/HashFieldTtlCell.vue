<script setup lang="ts">
import { keyLabel, type KeyId } from '@/lib/redisKey'
import { computed, ref, watch } from 'vue'
import Btn from '@/components/ui/Btn.vue'
import Pop from '@/components/ui/Pop.vue'
import TtlModePicker from '@/components/keys/TtlModePicker.vue'
import { setHashFieldTtl } from '@/api/redis'
import { formatDateTime } from '@/lib/format'
import { MAX_FIELD_EXPIRY_UNIX, fieldTtlOutcomeNotice, fieldTtlView } from '@/lib/hashFieldTtl'
import { hashFieldTtlCommandFor, newTtlDraft, useTtlDraft } from '@/lib/ttl'
import { useSettingsStore } from '@/stores/settings'
import { useUiStore } from '@/stores/ui'
import { stripMarks } from '@/lib/boldMarks'
import { t } from '@/i18n'

/**
 * Hash 表格里的「过期」单元格：读数 + 单字段 TTL 的 popover。
 *
 * 交互与 key 级的 `TtlChip` 一致（同一个 `TtlModePicker`、同一份 `useTtlDraft`），
 * 只是命令换成字段版本。倒计时不在这里算 —— 整张表共用一个 tick，`remaining` 由
 * `HashViewer` 现算后传进来。见 doc/frontend/ttl.md「Hash 字段 TTL」。
 */
const props = defineProps<{
  sessionId: string
  keyName: KeyId
  /** 展示用的字段名（`textOf`），只进命令预览 */
  field: string
  /** 原始字节，发给后端的是它 */
  fieldBase64: string
  remaining: number | null
  readonly: boolean
}>()
const emit = defineEmits<{ changed: [] }>()

const settings = useSettingsStore()
const ui = useUiStore()

const view = computed(() => fieldTtlView(props.remaining, settings.state.ttlSoonThreshold))

const open = ref(false)
const draft = ref(newTtlDraft(null))
const busy = ref(false)
const { seconds, absoluteMs, resultAt, problem, invalid, problemNow, value } = useTtlDraft(draft, {
  maxUnix: MAX_FIELD_EXPIRY_UNIX,
})

/** 每次打开都按当前剩余值重建草稿；已归零 / 已不存在的字段按「没有读数」处理。 */
watch(open, (isOpen) => {
  if (!isOpen) return
  const current = props.remaining
  draft.value = newTtlDraft(current !== null && (current > 0 || current === -1) ? current : null)
})

const preview = computed(
  () =>
    hashFieldTtlCommandFor(draft.value.mode, keyLabel(props.keyName), [props.field], seconds.value, absoluteMs.value)
      .preview,
)

async function apply(close: () => void) {
  if (invalid.value || busy.value) return
  // invalid 里的 Date.now() 不是响应式的：popover 开着不动时绝对时刻可能已经滑到过去
  const late = problemNow()
  if (late) {
    ui.notify('warn', late)
    return
  }
  busy.value = true
  const mode = draft.value.mode
  try {
    const [outcome] = await setHashFieldTtl(props.sessionId, props.keyName, [props.fieldBase64], mode, value.value)
    const notice = fieldTtlOutcomeNotice(outcome, mode)
    ui.notify(notice.kind, notice.text, notice.detail)
    close()
    // 不管结局如何都刷：字段已不在时表上那一行也该消失
    emit('changed')
  } catch (error) {
    ui.notifyError(error, t.ttl.updateFailed)
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <!-- 只读会话照常显示读数，只是点不开 -->
  <span
    v-if="readonly"
    class="dt-fttl"
    :class="`is-${view.state}`"
    :title="t.ttl.readonlyTitle"
  >
    {{ view.text }}
  </span>

  <!-- 外层 @click.stop：点读数不该顺带把这一行切成当前行 -->
  <span v-else @click.stop>
    <Pop v-model:open="open" :width="288" align="end">
      <template #trigger>
        <button type="button" class="dt-fttl" :class="`is-${view.state}`" :title="t.ttl.field.editTitle">
          {{ view.text }}
        </button>
      </template>

      <template #default="{ close }">
        <div class="pop-hd">{{ t.ttl.field.heading }}</div>
        <div class="pop-body">
          <!-- 命令名提示是 key 级的 PERSIST；字段版本的命令看底部预览 -->
          <TtlModePicker v-model="draft" hide-command-hints />
        </div>

        <div class="pop-note">
          <template v-if="invalid">
            <span style="color: var(--brand)">{{ problem }}</span>
          </template>
          <template v-else-if="resultAt">{{ stripMarks(t.ttl.expiresAt(formatDateTime(resultAt))) }}</template>
          <template v-else>{{ t.ttl.field.willPersist }}</template>
          <span class="cmd">{{ preview }}</span>
        </div>

        <div class="pop-ft">
          <span class="spacer" />
          <Btn size="sm" @click="close()">{{ t.common.cancel }}</Btn>
          <Btn size="sm" variant="primary" :disabled="busy || invalid" @click="apply(close)">{{ t.ttl.apply }}</Btn>
        </div>
      </template>
    </Pop>
  </span>
</template>
