<script setup lang="ts">
import { computed, ref, watchEffect } from 'vue'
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
 */
const props = defineProps<{
  consumers: StreamConsumer[]
  /** 默认不选这些（`base64Of(name)`）：认领给原持有者只是把闲置清零。都在里面时退回第一个。 */
  avoid?: ReadonlySet<string>
}>()
const target = defineModel<ConsumerTarget | null>({ required: true })

const initial = props.consumers.find((consumer) => !props.avoid?.has(base64Of(consumer.name))) ?? props.consumers[0]
const mode = ref<'existing' | 'new'>(initial ? 'existing' : 'new')
const existing = ref(initial ? base64Of(initial.name) : '')
const newName = ref('')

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
    <span
      class="radio"
      :class="{ on: mode === 'existing', 'streamtrim-radio-off': !consumers.length }"
      @click="consumers.length && (mode = 'existing')"
    />
    <span :class="{ muted: !consumers.length }">已有的消费者</span>
    <span class="select grow">
      <select
        v-model="existing"
        class="input mono streamclaim-select"
        aria-label="已有的消费者"
        :disabled="!consumers.length"
        @focus="mode = 'existing'"
      >
        <option v-for="consumer in consumers" :key="base64Of(consumer.name)" :value="base64Of(consumer.name)">
          {{ textOf(consumer.name) }}（待确认 {{ formatCount(consumer.pending) }}）
        </option>
      </select>
      <span class="caret"><Icon name="chevron-down" :size="12" /></span>
    </span>
  </label>
  <p v-if="!consumers.length" class="streamtrim-note">这个组还没有消费者</p>

  <label class="pop-opt">
    <span class="radio" :class="{ on: mode === 'new' }" @click="mode = 'new'" />
    <span>新名字</span>
    <input
      v-model="newName"
      class="input mono grow"
      spellcheck="false"
      placeholder="消费者名"
      aria-label="新的消费者名"
      @focus="mode = 'new'"
    />
  </label>
  <p v-if="mode === 'new'" class="streamtrim-note">
    <template v-if="sameAsExisting">已有同名的消费者，会认领给它。</template>
    <template v-else>服务端会建出这个消费者。名字按 UTF-8 编码，首尾空格也算在名字里。</template>
  </p>
</template>
