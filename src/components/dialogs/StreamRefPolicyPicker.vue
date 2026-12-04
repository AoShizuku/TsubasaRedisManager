<script setup lang="ts">
import type { RefPolicyOption } from '@/lib/streamWrite'
import type { StreamRefPolicy } from '@/types/ipc'

/**
 * 引用策略（KEEPREF / DELREF / ACKED）的单选，每一项下面写出后果。
 * 条目页的删除、裁剪与待确认消息的「确认并删除」共用；选项与文案由调用方给（`ENTRY_REF_POLICIES` /
 * `ACK_REF_POLICIES`）：同一个策略，对条目页说的是「所有消费组」，对确认并删除说的是「其他组」。
 * 单选是 `<button>`：外层的 fieldset 禁用时一起禁用（`<span @click>` 拦不住）。见 doc/frontend/stream-viewer.md「引用策略」。
 */
defineProps<{ options: readonly RefPolicyOption[] }>()
const policy = defineModel<StreamRefPolicy>({ required: true })
</script>

<template>
  <template v-for="option in options" :key="option.value">
    <label class="pop-opt">
      <button
        type="button"
        class="radio"
        :class="{ on: policy === option.value }"
        :aria-pressed="policy === option.value"
        :aria-label="option.label"
        @click="policy = option.value"
      />
      <span>{{ option.label }}</span>
    </label>
    <p class="streamtrim-note">{{ option.effect }}</p>
  </template>
</template>
