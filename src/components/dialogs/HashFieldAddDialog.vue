<script setup lang="ts">
import type { KeyId } from '@/lib/redisKey'
import { computed, ref } from 'vue'
import Btn from '@/components/ui/Btn.vue'
import Dlg from '@/components/ui/Dlg.vue'
import Icon from '@/components/ui/Icon.vue'
import TtlModePicker from '@/components/keys/TtlModePicker.vue'
import { setHashField } from '@/api/redis'
import { toFault } from '@/api/invoke'
import { formatDateTime } from '@/lib/format'
import { base64FromText } from '@/lib/redisText'
import { MAX_FIELD_EXPIRY_UNIX } from '@/lib/hashFieldTtl'
import { newTtlDraft, useTtlDraft } from '@/lib/ttl'
import { splitBold } from '@/lib/boldMarks'
import { t } from '@/i18n'
import { useSessionsStore } from '@/stores/sessions'
import type { HashFieldInitialTtl } from '@/types/ipc'

/**
 * 新增 Hash 字段，可选过期时间（默认不过期）。只在能力 hashFieldTtl 可用时由 `HashViewer` 挂载；
 * 不可用时新增仍走原来的 `ui.prompt`，界面与没有这个功能时一样。
 *
 * 选了过期时间：值与过期时间由后端一次原子写下（`setHashField` 的 `ttl`）。
 * 选「不过期」：不传 `ttl`，和普通保存同一条路径 —— 字段若其实已经存在，它原有的过期时间保留。
 * 见 doc/frontend/ttl.md「Hash 字段 TTL」。
 *
 * 由父组件 `v-if` 挂载；关窗只发 `close`，成功发 `added`，刷新归父组件。
 */
const props = defineProps<{ sessionId: string; keyName: KeyId }>()
const emit = defineEmits<{ close: []; added: [] }>()

const sessions = useSessionsStore()
const session = computed(() => sessions.sessions.get(props.sessionId))
const scopeLabel = computed(() => (session.value ? `${session.value.name} / db${session.value.db}` : ''))

const busy = ref(false)
const open = computed({ get: () => true, set: (value) => { if (!value && !busy.value) emit('close') } })
const error = ref('')

const field = ref('')
const value = ref('')
const draft = ref(newTtlDraft(null))
const { resultAt, problem, invalid, problemNow, value: ttlValue } = useTtlDraft(draft, {
  maxUnix: MAX_FIELD_EXPIRY_UNIX,
})
const canSubmit = computed(() => !busy.value && field.value !== '' && !invalid.value)

function initialTtl(): HashFieldInitialTtl | null {
  const mode = draft.value.mode
  if (mode === 'persist' || ttlValue.value === null) return null
  return { mode, value: ttlValue.value }
}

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
  try {
    await setHashField(
      props.sessionId,
      props.keyName,
      base64FromText(field.value),
      base64FromText(value.value),
      initialTtl(),
    )
    emit('added')
  } catch (cause) {
    error.value = toFault(cause).text
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <Dlg v-model:open="open" :title="t.ttl.addField.title" :description="scopeLabel" :width="520" :busy="busy">
    <div class="form">
      <fieldset class="keywrite-fieldset" :disabled="busy">
        <div class="form-sec">
          <div class="field">
            <label>{{ t.ttl.addField.field }}</label>
            <div class="field-ctl">
              <input v-model="field" class="input mono grow" spellcheck="false" @input="error = ''" />
            </div>
          </div>
          <div class="field" style="align-items: start">
            <label>{{ t.ttl.addField.value }}</label>
            <div class="field-ctl">
              <textarea v-model="value" class="input mono grow" rows="8" spellcheck="false" />
            </div>
          </div>
        </div>

        <div class="form-sec">
          <div class="cap">{{ t.ttl.heading }}</div>
          <div class="pop-body" style="padding: 0">
            <!-- 不显示 PERSIST 提示：值与过期时间一起落地，单列一条命令名会让人以为会多发一条 -->
            <TtlModePicker v-model="draft" hide-command-hints />
          </div>
          <p v-if="invalid" class="field-err" style="grid-column: auto; margin-top: 6px">{{ problem }}</p>
          <p v-else-if="resultAt" class="field-hint" style="grid-column: auto; margin-top: 6px">
            <template v-for="(seg, i) in splitBold(t.ttl.expiresAt(formatDateTime(resultAt)))" :key="i"><b v-if="seg.bold" class="num">{{ seg.text }}</b><template v-else>{{ seg.text }}</template></template>
          </p>
          <p v-else class="field-hint" style="grid-column: auto; margin-top: 6px">
            {{ t.ttl.addField.persistHint }}
          </p>
        </div>
      </fieldset>

      <div v-if="error" class="banner banner-danger selectable" style="margin-top: 14px" role="alert">
        <Icon name="alert-triangle" :size="16" />
        <span>{{ error }}</span>
      </div>
    </div>

    <template #footer>
      <span class="spacer" />
      <Btn :disabled="busy" @click="open = false">{{ t.common.cancel }}</Btn>
      <Btn variant="primary" :disabled="!canSubmit" :icon="busy ? 'loader' : undefined" @click="submit">
        {{ busy ? t.ttl.addField.saving : t.common.save }}
      </Btn>
    </template>
  </Dlg>
</template>
