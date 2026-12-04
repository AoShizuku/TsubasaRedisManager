<script setup lang="ts">
import { computed, ref, watch, watchEffect } from 'vue'
import Icon from '@/components/ui/Icon.vue'
import { formatCount } from '@/lib/format'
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
      aria-label="已有的消费者"
      :disabled="!consumers.length"
      @click="pickMode('existing')"
    />
    <span :class="{ muted: !consumers.length }">已有的消费者</span>
    <span class="select grow">
      <select
        v-model="existing"
        class="input mono streamclaim-select"
        aria-label="已有的消费者"
        :disabled="!consumers.length"
        @focus="pickMode('existing')"
        @change="touched = true"
      >
        <option v-for="consumer in consumers" :key="base64Of(consumer.name)" :value="base64Of(consumer.name)">
          {{ textOf(consumer.name) }}（待确认 {{ formatCount(consumer.pending) }}）
        </option>
      </select>
      <span class="caret"><Icon name="chevron-down" :size="12" /></span>
    </span>
  </label>
  <template v-if="!consumers.length">
    <p v-if="status === 'loading'" class="streamtrim-note">正在读取这个组的消费者…</p>
    <p v-else-if="status === 'error'" class="streamtrim-note is-err">
      读不到这个组的消费者，只能填名字。和已有消费者同名时就是认领给它。
    </p>
    <p v-else class="streamtrim-note">这个组还没有消费者</p>
  </template>

  <label class="pop-opt">
    <button
      type="button"
      class="radio"
      :class="{ on: mode === 'new' }"
      :aria-pressed="mode === 'new'"
      aria-label="新名字"
      @click="pickMode('new')"
    />
    <span>新名字</span>
    <input
      v-model="newName"
      class="input mono grow"
      spellcheck="false"
      placeholder="消费者名"
      aria-label="新的消费者名"
      @focus="pickMode('new')"
      @input="touched = true"
    />
  </label>
  <p v-if="mode === 'new'" class="streamtrim-note">
    <template v-if="sameAsExisting">已有同名的消费者，会认领给它。</template>
    <template v-else-if="status !== 'ok'">名字按 UTF-8 编码，首尾空格也算在名字里；没有这个消费者时服务端会建出来。</template>
    <template v-else>服务端会建出这个消费者。名字按 UTF-8 编码，首尾空格也算在名字里。</template>
  </p>
</template>
