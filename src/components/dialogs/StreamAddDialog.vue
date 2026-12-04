<script setup lang="ts">
import { keyLabel, isBinaryKey, type KeyId } from '@/lib/redisKey'
import { computed, ref } from 'vue'
import Dlg from '@/components/ui/Dlg.vue'
import Btn from '@/components/ui/Btn.vue'
import Icon from '@/components/ui/Icon.vue'
import ByteRowsEditor from './ByteRowsEditor.vue'
import { addStreamEntry } from '@/api/redis'
import { toFault } from '@/api/invoke'
import { MAX_INITIAL_BYTES, MAX_INITIAL_ROWS, newInitialRow, type InitialRow } from '@/lib/keyCreation'
import { parseXaddId, streamFieldInputs } from '@/lib/streamWrite'
import { useSessionsStore } from '@/stores/sessions'

/**
 * Stream「追加消息」（XADD）。
 *
 * 由父组件 `v-if` 挂载，关窗只发 `close`。成功发 `added(新 ID)`，取回与插入归父组件。
 * 骨架与新建 Key 对话框相同（doc/frontend/key-write-dialog.md）：失败写在对话框里、不关窗，
 * 后端已翻译的「ID 过小」错误原样显示。只读会话由父组件不给入口，这里不判。
 */
const props = defineProps<{ sessionId: string; keyName: KeyId }>()
const emit = defineEmits<{ close: []; added: [id: string] }>()

const sessions = useSessionsStore()
const session = computed(() => sessions.sessions.get(props.sessionId))
const scopeLabel = computed(() => (session.value ? `${session.value.name} / db${session.value.db}` : ''))

const busy = ref(false)
const open = computed({ get: () => true, set: value => { if (!value && !busy.value) emit('close') } })
const id = ref('*')
const rows = ref<InitialRow[]>([newInitialRow()])
const error = ref('')
const parsedId = computed(() => parseXaddId(id.value))
const canSubmit = computed(() => !busy.value && parsedId.value.ok)
const rowsHint = `字段允许重名，至少一行，最多 ${MAX_INITIAL_ROWS} 行，合计不超过 ${MAX_INITIAL_BYTES / 1024 / 1024} MiB`

async function submit() {
  const parsed = parsedId.value
  if (!canSubmit.value || !parsed.ok) return
  busy.value = true
  error.value = ''
  try {
    const added = await addStreamEntry(props.sessionId, props.keyName, parsed.value, streamFieldInputs(rows.value))
    emit('added', added)
  } catch (cause) {
    error.value = toFault(cause).text
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <Dlg v-model:open="open" title="追加消息" :description="scopeLabel" :busy="busy">
    <div class="form">
      <fieldset class="keywrite-fieldset" :disabled="busy">
        <div class="form-sec">
          <div class="cap">目标</div>
          <div class="field">
            <label>Key</label>
            <div class="field-ctl">
              <span class="keywrite-key mono selectable">{{ keyLabel(keyName) }}</span>
              <span v-if="isBinaryKey(keyName)" class="key-bin">二进制</span>
            </div>
          </div>
          <div class="field">
            <label for="stream-add-id">ID</label>
            <div class="field-ctl">
              <input
                id="stream-add-id"
                v-model="id"
                class="input mono num"
                spellcheck="false"
                placeholder="*"
                :aria-invalid="!parsedId.ok"
                @input="error = ''"
                @keydown.enter="submit"
              />
            </div>
            <p v-if="!parsedId.ok" class="field-err">{{ parsedId.reason }}</p>
            <p v-else class="field-hint">
              * 由服务端生成。显式 ID 必须大于该 Stream 生成过的最大 ID，已删除的条目也算。
            </p>
          </div>
        </div>

        <div class="form-sec">
          <div class="cap">字段</div>
          <ByteRowsEditor v-model="rows" shape="pair" :hint="rowsHint" />
        </div>
      </fieldset>

      <div v-if="error" class="banner banner-danger selectable" style="margin-top: 14px" role="alert">
        <Icon name="alert-triangle" :size="16" />
        <span>{{ error }}</span>
      </div>
    </div>

    <template #footer>
      <span class="bulk-note">追加到 Stream 末尾；Key 不存在时会新建</span>
      <span class="spacer" />
      <Btn :disabled="busy" @click="open = false">取消</Btn>
      <Btn variant="primary" :disabled="!canSubmit" :icon="busy ? 'loader' : undefined" @click="submit">
        {{ busy ? '处理中…' : '追加' }}
      </Btn>
    </template>
  </Dlg>
</template>
