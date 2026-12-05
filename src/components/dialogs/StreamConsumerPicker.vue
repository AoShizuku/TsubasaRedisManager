<script setup lang="ts">
import { computed, ref, watch, watchEffect } from 'vue'
import Icon from '@/components/ui/Icon.vue'
import { t } from '@/i18n'
import { base64FromText, base64Of, textOf } from '@/lib/redisText'
import type { ConsumerTarget } from '@/lib/streamGroups'
import type { StreamConsumer } from '@/types/ipc'

/**
 * 认领的目标消费者：已有的（下拉，带各自的待确认数）或新名字（服务端会建出来）。
 * 认领（StreamClaimDialog）与批量认领（StreamAutoclaimDialog）共用，见 doc/frontend/stream-viewer.md「认领」。
 *
 * 选好的目标经 v-model 给出，没选好（新名字为空）时是 null。只渲染选项本身，分节与标题归对话框。
 * 单选是 `<button>`：外层 fieldset 禁用时一起禁用（`<span @click>` 拦不住）。
 */
const props = defineProps<{
  consumers: StreamConsumer[]
  /** 消费者列表的读取状态：还在读、读不到时 `consumers` 是空的，但那不等于「这个组还没有消费者」。 */
  status: 'loading' | 'ok' | 'error'
  /** 默认不选这些（`base64Of(name)`）：认领给原持有者只是把闲置清零。都在里面时退回第一个。 */
  avoid?: ReadonlySet<string>
}>()
const target = defineModel<ConsumerTarget | null>({ required: true })

const mode = ref<'existing' | 'new'>('new')
const existing = ref('')
const newName = ref('')
/** 用户动过选择：之后列表再变（到达、重读）都不替他改。 */
const touched = ref(false)

function applyDefault() {
  const initial = props.consumers.find((consumer) => !props.avoid?.has(base64Of(consumer.name))) ?? props.consumers[0]
  mode.value = initial ? 'existing' : 'new'
  existing.value = initial ? base64Of(initial.name) : ''
}
applyDefault()

/**
 * 打开时列表可能还在读（或读失败后重读回来）：用户没动过、手上也还没有一个选好的目标时补算默认值。
 * 已经有目标时不动 —— 失败后父组件重读出一个新数组，不能把用户看过的目标悄悄换掉。
 */
watch(
  () => props.consumers,
  () => {
    if (!touched.value && target.value === null) applyDefault()
  },
)

function pickMode(value: 'existing' | 'new') {
  if (value === 'existing' && !props.consumers.length) return
  touched.value = true
  mode.value = value
}

/** 新名字按 UTF-8 编码发出去；和已有消费者的名字字节相同时，就是认领给它。 */
const sameAsExisting = computed(() => {
  if (mode.value !== 'new' || newName.value === '') return null
  const encoded = base64FromText(newName.value)
  return props.consumers.find((consumer) => base64Of(consumer.name) === encoded) ?? null
})

watchEffect(() => {
  if (mode.value === 'existing') {
    const consumer = props.consumers.find((candidate) => base64Of(candidate.name) === existing.value)
    target.value = consumer ? { base64: existing.value, label: textOf(consumer.name) } : null
    return
  }
  // 不 trim：名字是字节，首尾空格也是名字的一部分
  target.value = newName.value === '' ? null : { base64: base64FromText(newName.value), label: newName.value }
})
</script>

<template>
  <label class="pop-opt">
    <button
      type="button"
      class="radio"
      :class="{ on: mode === 'existing' }"
      :aria-pressed="mode === 'existing'"
      :aria-label="t.streamGroups.picker.existing"
      :disabled="!consumers.length"
      @click="pickMode('existing')"
    />
    <span :class="{ muted: !consumers.length }">{{ t.streamGroups.picker.existing }}</span>
    <span class="select grow">
      <select
        v-model="existing"
        class="input mono streamclaim-select"
        :aria-label="t.streamGroups.picker.existing"
        :disabled="!consumers.length"
        @focus="pickMode('existing')"
        @change="touched = true"
      >
        <option v-for="consumer in consumers" :key="base64Of(consumer.name)" :value="base64Of(consumer.name)">
          {{ t.streamGroups.picker.option(textOf(consumer.name), consumer.pending) }}
        </option>
      </select>
      <span class="caret"><Icon name="chevron-down" :size="12" /></span>
    </span>
  </label>
  <template v-if="!consumers.length">
    <p v-if="status === 'loading'" class="streamtrim-note">{{ t.streamGroups.picker.loading }}</p>
    <p v-else-if="status === 'error'" class="streamtrim-note is-err">{{ t.streamGroups.picker.failed }}</p>
    <p v-else class="streamtrim-note">{{ t.streamGroups.noConsumers }}</p>
  </template>

  <label class="pop-opt">
    <button
      type="button"
      class="radio"
      :class="{ on: mode === 'new' }"
      :aria-pressed="mode === 'new'"
      :aria-label="t.streamGroups.picker.newName"
      @click="pickMode('new')"
    />
    <span>{{ t.streamGroups.picker.newName }}</span>
    <input
      v-model="newName"
      class="input mono grow"
      spellcheck="false"
      :placeholder="t.streamGroups.picker.newNamePlaceholder"
      :aria-label="t.streamGroups.picker.newNameInput"
      @focus="pickMode('new')"
      @input="touched = true"
    />
  </label>
  <p v-if="mode === 'new'" class="streamtrim-note">
    <template v-if="sameAsExisting">{{ t.streamGroups.picker.sameName }}</template>
    <template v-else-if="status !== 'ok'">{{ t.streamGroups.picker.newNameHintUnknown }}</template>
    <template v-else>{{ t.streamGroups.picker.newNameHint }}</template>
  </p>
</template>
