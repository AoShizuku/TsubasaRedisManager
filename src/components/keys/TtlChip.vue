<script setup lang="ts">
import { keyLabel, type KeyId } from '@/lib/redisKey'
import { computed, ref, watch } from 'vue'
import Btn from '@/components/ui/Btn.vue'
import Icon from '@/components/ui/Icon.vue'
import Pop from '@/components/ui/Pop.vue'
import TtlModePicker from './TtlModePicker.vue'
import { setKeyTtl } from '@/api/redis'
import { formatDateTime, formatTtl, ttlState } from '@/lib/format'
import { newTtlDraft, ttlCommandFor, useTtlCountdown, useTtlDraft } from '@/lib/ttl'
import { useSettingsStore } from '@/stores/settings'
import { useUiStore } from '@/stores/ui'
import { stripMarks } from '@/lib/boldMarks'
import { t } from '@/i18n'

/**
 * TTL 既是读数也是入口，所以它是控件而不是元数据 ——
 * 它是元信息里唯一会自己变化、唯一自带破坏性、唯一被高频修改的一项。
 * 详见 doc/frontend/ttl.md「TTL 是控件，不是元数据」。
 */
const props = defineProps<{
  sessionId: string
  keyName: KeyId
  ttl: number | null
  readonly: boolean
}>()

const emit = defineEmits<{
  changed: [ttl: number]
  /** 本地倒计时归零，或服务端报了 0（剩不到 500ms）：该去服务端确认它还在不在了 */
  expired: []
}>()

const settings = useSettingsStore()
const ui = useUiStore()

const source = computed(() => props.ttl)
const { remaining } = useTtlCountdown(source, () => emit('expired'))

const state = computed(() =>
  remaining.value === null ? 'persist' : ttlState(remaining.value, settings.state.ttlSoonThreshold),
)
const text = computed(() => (remaining.value === null ? '—' : formatTtl(remaining.value)))

/* ── 编辑 ─────────────────────────────────────────────── */

const open = ref(false)
const draft = ref(newTtlDraft(null))
const busy = ref(false)

const { seconds, absoluteMs, resultAt, problem, invalid, value } = useTtlDraft(draft)

/** 每次打开都按当前实际值重置，避免残留上一次的输入。 */
watch(open, (isOpen) => {
  if (isOpen) draft.value = newTtlDraft(remaining.value)
})

const preview = computed(
  () => ttlCommandFor(draft.value.mode, keyLabel(props.keyName), seconds.value, absoluteMs.value).preview,
)

async function apply(close: () => void) {
  if (invalid.value) return
  busy.value = true
  try {
    await setKeyTtl(props.sessionId, props.keyName, draft.value.mode, value.value)
    // 应用成功后立刻切到新值，不等下一次刷新
    emit(
      'changed',
      draft.value.mode === 'persist'
        ? -1
        : Math.floor((resultAt.value!.getTime() - Date.now()) / 1000),
    )
    ui.notify('ok', t.ttl.updated)
    close()
  } catch (error) {
    ui.notifyError(error, t.ttl.updateFailed)
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <!-- 只读连接下 chip 照常显示读数（读值本身有价值），只是点不开 -->
  <button
    v-if="readonly"
    class="ttl"
    :class="`is-${state}`"
    disabled
    :title="t.ttl.readonlyTitle"
  >
    <Icon name="clock" :size="12" />
    <span class="val">{{ text }}</span>
  </button>

  <Pop v-else v-model:open="open" :width="288" align="end">
    <template #trigger>
      <button class="ttl" :class="`is-${state}`" :title="t.ttl.editTitle">
        <Icon name="clock" :size="12" />
        <span class="val">{{ text }}</span>
        <Icon class="caret" name="chevron-down" :size="12" />
      </button>
    </template>

    <template #default="{ close }">
      <div class="pop-hd">{{ t.ttl.heading }}</div>
      <div class="pop-body">
        <TtlModePicker v-model="draft" />
      </div>

      <div class="pop-note">
        <template v-if="invalid">
          <span style="color: var(--brand)">{{ problem }}</span>
        </template>
        <template v-else-if="resultAt">{{ stripMarks(t.ttl.expiresAt(formatDateTime(resultAt))) }}</template>
        <template v-else>{{ t.ttl.keyWillPersist }}</template>
        <span class="cmd">{{ preview }}</span>
      </div>

      <div class="pop-ft">
        <span class="spacer" />
        <Btn size="sm" @click="close()">{{ t.common.cancel }}</Btn>
        <Btn size="sm" variant="primary" :disabled="busy || invalid" @click="apply(close)">
          {{ t.ttl.apply }}
        </Btn>
      </div>
    </template>
  </Pop>
</template>
