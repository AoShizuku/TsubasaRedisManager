<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import Btn from '@/components/ui/Btn.vue'
import Dlg from '@/components/ui/Dlg.vue'
import Icon from '@/components/ui/Icon.vue'
import { t } from '@/i18n'
import { useUiStore } from '@/stores/ui'
import type { SecretField, TransientSecrets } from '@/types/ipc'

const ui = useUiStore()

function emptyValues(): Record<SecretField, string> {
  return {
    redisAuth: '',
    sshPassword: '',
    sshPassphrase: '',
    sentinelNodePassword: '',
  }
}

/* 密码输入只留在这里的局部 ref，绝不写进 Pinia；提交或关闭时立刻清空。 */
const values = ref<Record<SecretField, string>>(emptyValues())
const inputElements = new Map<SecretField, HTMLInputElement>()

const state = computed(() => ui.secretPromptState)

const open = computed({
  get: () => !!state.value,
  set: (value: boolean) => {
    if (!value) cancel()
  },
})

const focusField = computed<SecretField | null>(() => {
  const current = state.value
  if (!current || !current.fields.length) return null
  if (current.missingField && current.fields.includes(current.missingField)) {
    return current.missingField
  }
  return current.fields[0]
})

const canSubmit = computed(() =>
  !!state.value?.fields.some((field) => values.value[field].trim().length > 0),
)

function setInputRef(field: SecretField, el: unknown) {
  if (el instanceof HTMLInputElement) inputElements.set(field, el)
  else inputElements.delete(field)
}

watch(state, async (next) => {
  values.value = emptyValues()
  if (!next) {
    inputElements.clear()
    return
  }
  await nextTick()
  const target = focusField.value
  if (target) inputElements.get(target)?.focus()
})

function cancel() {
  values.value = emptyValues()
  ui.resolveSecretPrompt(null)
}

function submit() {
  const current = state.value
  if (!current || !canSubmit.value) return
  const result: TransientSecrets = {}
  for (const field of current.fields) {
    const raw = values.value[field]
    if (raw.trim().length > 0) result[field] = raw
  }
  values.value = emptyValues()
  ui.resolveSecretPrompt(result)
}
</script>

<template>
  <Dlg
    v-model:open="open"
    :title="t.connection.transient.title"
    :description="state?.connectionName"
    :width="440"
  >
    <form v-if="state" class="form" @submit.prevent="submit">
      <div v-if="state.reason" class="banner banner-warn" style="margin-bottom: 12px">
        <Icon name="alert-triangle" :size="16" />
        <span>{{ state.reason }}</span>
      </div>

      <div v-for="field in state.fields" :key="field" class="field">
        <label :for="`secret-prompt-${field}`">{{ t.connection.transient.fields[field] }}</label>
        <div class="field-ctl">
          <input
            :id="`secret-prompt-${field}`"
            :ref="(el) => setInputRef(field, el)"
            v-model="values[field]"
            class="input grow"
            type="password"
            autocomplete="off"
            @keydown.enter.prevent="submit"
          />
          <span v-if="field === state.missingField" class="tag tag-warn">
            {{ t.connection.transient.missing }}
          </span>
        </div>
      </div>

      <p class="field-hint" style="grid-column: auto; margin-top: 10px; line-height: 1.55">
        {{ t.connection.transient.note }}
      </p>
    </form>

    <template #footer>
      <template v-if="state">
        <span class="spacer" />
        <Btn @click="cancel">{{ t.common.cancel }}</Btn>
        <Btn variant="primary" :disabled="!canSubmit" @click="submit">
          {{ t.connection.transient.connect }}
        </Btn>
      </template>
    </template>
  </Dlg>
</template>
