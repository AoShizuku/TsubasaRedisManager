<script setup lang="ts">
import { computed, nextTick, onMounted, ref } from 'vue'
import Btn from '@/components/ui/Btn.vue'
import Dlg from '@/components/ui/Dlg.vue'
import Icon from '@/components/ui/Icon.vue'
import Seg from '@/components/ui/Seg.vue'
import JsonCrumbs from './JsonCrumbs.vue'
import { useJsonWriteForm } from './useJsonWriteForm'
import { offsetOf, type TextPosition } from '@/lib/jsonText'
import type { JsonEditTarget, JsonNodeRef } from '@/lib/jsonTree'
import { containerOfRequest, insertIndexOf, type JsonWriteEffect, type JsonWriteRequest } from '@/lib/jsonWrite'
import type { KeyId } from '@/lib/redisKey'
import { t } from '@/i18n'

/**
 * 树上的写：修改一个标量或字符串的值、给对象新增字段、往数组里插入元素。一个对话框三种形态。
 * 失败时输入都留着，原因写在对话框里；树怎么跟着变由 `JsonViewer` 拿 `written` 的结果去做。
 * 见 doc/frontend/json-viewer.md「写」。
 */
const props = defineProps<{ sessionId: string; keyName: KeyId; request: JsonWriteRequest }>()
const emit = defineEmits<{
  close: []
  written: [effect: JsonWriteEffect]
  /** 目标或父路径已不在 / 已变了种类：刷新它所在的容器 */
  refresh: [ref: JsonNodeRef]
  /** 名字拼不成路径：到这个对象的文本里去加 */
  editText: [target: JsonEditTarget]
  /** 用户看过、复制过输入之后，确认 key 已经没了 */
  vanished: []
}>()

const form = useJsonWriteForm({ sessionId: props.sessionId, keyName: props.keyName, request: props.request })

const valueInput = ref<HTMLTextAreaElement | null>(null)
const nameInput = ref<HTMLInputElement | null>(null)

onMounted(async () => {
  await form.prepare()
  await nextTick()
  if (props.request.kind === 'addField') nameInput.value?.focus()
  else valueInput.value?.focus()
})

const title = computed(() => {
  const request = props.request
  if (request.kind === 'insert') return request.place.kind === 'append' ? t.json.write.title.append : t.json.write.title.insert
  return t.json.write.title[request.kind]
})

const submitLabel = computed(() => t.json.write.submit[props.request.kind])

/** 写到哪里：修改的是这个节点，新增、插入的是那个容器 */
const targetTrail = computed(() => {
  const request = props.request
  if (request.kind === 'edit') return request.ref.trail
  return containerOfRequest(request).trail
})

const positionNote = computed(() => {
  const request = props.request
  if (request.kind !== 'insert') return null
  const index = insertIndexOf(request.place)
  return index === null ? t.json.write.appendAt : t.json.write.insertAt(index)
})

const modeOptions = computed(() => [
  { value: 'json', label: t.json.write.modeJson },
  {
    value: 'string',
    label: t.json.write.modeString,
    // 字符串里有回车符：文本框会把它换成换行，字符串写法保存就丢了
    disabled: form.stringBlocked.value !== null,
    title: form.stringBlocked.value ?? undefined,
  },
])

const modeModel = computed({
  get: () => form.mode.value,
  set: (value: string) => form.setMode(value === 'string' ? 'string' : 'json'),
})

function onPaste(event: ClipboardEvent) {
  form.notePaste(event.clipboardData?.getData('text') ?? '')
}

const hint = computed(() => (form.mode.value === 'json' ? t.json.write.hintJson : t.json.write.hintString))

const inputLocked = computed(() => form.loading.value || form.blocked.value !== null || form.submitting.value)

/** 后端报的是值文本里的位置：选中它，光标落在出错处 */
function selectPosition(position: TextPosition) {
  const input = valueInput.value
  if (!input) return
  const start = offsetOf(form.text.value, position)
  input.focus()
  input.setSelectionRange(start, Math.min(form.text.value.length, start + 1))
}

async function submit() {
  const effect = await form.submit()
  if (effect) {
    emit('written', effect)
    return
  }
  const problem = form.problem.value
  if (!problem) return
  if (problem.kind === 'targetGone') emit('refresh', containerOfRequest(props.request))
  if (problem.kind === 'invalid' && problem.position) selectPosition(problem.position)
}

function editInContainer() {
  emit('editText', { ref: containerOfRequest(props.request), focusName: null })
}

const open = computed({
  get: () => true,
  set: (value: boolean) => {
    if (!value && !form.submitting.value) emit('close')
  },
})
</script>

<template>
  <Dlg v-model:open="open" :title="title" :width="600" :busy="form.submitting.value">
    <div class="form jwrite">
      <div class="field">
        <label>{{ t.json.write.target }}</label>
        <div class="field-ctl jwrite-target"><JsonCrumbs :trail="targetTrail" /></div>
        <p v-if="positionNote" class="field-hint">{{ positionNote }}</p>
      </div>

      <div v-if="request.kind === 'addField'" class="field">
        <label>{{ t.json.write.name }}</label>
        <div class="field-ctl">
          <!-- 字段名是数据：等宽 -->
          <input
            ref="nameInput"
            v-model="form.name.value"
            class="input mono"
            spellcheck="false"
            :disabled="form.submitting.value"
            @keydown.enter.prevent="valueInput?.focus()"
          />
        </div>
      </div>

      <div class="field jwrite-value-field">
        <label>{{ t.json.write.value }}</label>
        <div class="jwrite-value">
          <Seg v-model="modeModel" :options="modeOptions" />
          <textarea
            ref="valueInput"
            v-model="form.text.value"
            class="input mono jwrite-text"
            rows="8"
            spellcheck="false"
            :readonly="inputLocked"
            @keydown.ctrl.enter.prevent="submit"
            @keydown.meta.enter.prevent="submit"
            @paste="onPaste"
          />
          <p class="jwrite-hint">{{ hint }}</p>
        </div>
      </div>

      <div v-if="form.stringBlocked.value" class="banner banner-info">
        <Icon name="info" :size="16" />
        <span>{{ form.stringBlocked.value }}</span>
      </div>
      <div v-if="form.crPasted.value" class="banner banner-warn">
        <Icon name="alert-triangle" :size="16" />
        <span>{{ t.json.write.crPasted }}</span>
      </div>
      <div v-if="form.loading.value" class="banner banner-info">
        <Icon name="loader" :size="16" />
        <span>{{ t.json.write.loadingFull }}</span>
      </div>
      <div v-else-if="form.blocked.value" class="banner banner-warn">
        <Icon name="alert-triangle" :size="16" />
        <span>{{ form.blocked.value }}</span>
      </div>

      <!-- 失败的原因留在这里，输入都还在 -->
      <template v-if="form.problem.value">
        <div v-if="form.problem.value.kind === 'keyGone'" class="banner banner-danger">
          <Icon name="alert-circle" :size="16" />
          <span class="grow">{{ t.json.write.keyGone }}</span>
          <Btn size="sm" icon="copy" @click="form.copyInput()">{{ t.json.write.copyInput }}</Btn>
          <Btn size="sm" icon="refresh" @click="emit('vanished')">{{ t.json.text.recheckKey }}</Btn>
        </div>
        <div v-else-if="form.problem.value.kind === 'unaddressable'" class="banner banner-danger">
          <Icon name="alert-circle" :size="16" />
          <span class="grow">{{ request.kind === 'addField' ? t.json.write.unaddressableName : form.problem.value.message }}</span>
          <Btn v-if="request.kind === 'addField'" size="sm" icon="file-text" @click="editInContainer">
            {{ t.json.write.editInContainer }}
          </Btn>
        </div>
        <div v-else-if="form.problem.value.kind === 'targetGone'" class="banner banner-danger">
          <Icon name="alert-circle" :size="16" />
          <span class="selectable">{{ t.json.write.targetGone(form.problem.value.message) }}</span>
        </div>
        <div v-else class="banner banner-danger">
          <Icon name="alert-circle" :size="16" />
          <span class="selectable">{{ form.problem.value.message }}</span>
        </div>
      </template>
    </div>

    <template #footer>
      <span class="spacer" />
      <Btn :disabled="form.submitting.value" @click="emit('close')">{{ t.common.cancel }}</Btn>
      <Btn variant="primary" :disabled="!form.canSubmit.value" @click="submit">
        {{ form.submitting.value ? t.common.processing : submitLabel }}
      </Btn>
    </template>
  </Dlg>
</template>
