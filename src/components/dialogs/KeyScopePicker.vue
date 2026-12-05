<script setup lang="ts">
import type { KeyScope } from '@/lib/keyScope'
import { splitBold } from '@/lib/boldMarks'
import { t } from '@/i18n'

/**
 * 作用范围：「已选中的 N 个 Key」/「匹配模式」二选一。批量 TTL、批量删除、导出三处共用。
 *
 * 硬标准是**不要编数字**（doc/frontend/batch.md「作用范围」）：显式列表的数量确定，直接写；
 * 模式的命中数在 SCAN 之前未知，没有 `estimated` 就写「数量未知」。
 *
 * 试算只属于批量对话框：它们把 [试算] 按钮放进 `pattern-action` 插槽、把结果传给 `estimated`，
 * 作废时机（改模式就作废）也由它们管。导出是读操作，不试算，两样都不传。
 */
withDefaults(
  defineProps<{
    /** 勾选来的 key 数；0 时显式列表置灰 */
    selectedCount: number
    /** 试算出的命中数；null = 未知 */
    estimated?: number | null
  }>(),
  { estimated: null },
)

const scope = defineModel<KeyScope>('scope', { required: true })
const pattern = defineModel<string>('pattern', { required: true })
</script>

<template>
  <div class="form-sec">
    <div class="cap">{{ t.batch.scope.heading }}</div>

    <label class="pop-opt">
      <span
        class="radio"
        :class="{ on: scope === 'keys' }"
        @click="selectedCount > 0 && (scope = 'keys')"
      />
      <span :class="{ muted: selectedCount === 0 }">
        <template v-for="(seg, i) in splitBold(t.batch.scope.selected(selectedCount))" :key="i"><b v-if="seg.bold" class="num">{{ seg.text }}</b><template v-else>{{ seg.text }}</template></template>
      </span>
      <span v-if="selectedCount === 0" class="muted" style="font-size: var(--fs-11)">
        {{ t.batch.scope.noneSelected }}
      </span>
    </label>

    <label class="pop-opt">
      <span class="radio" :class="{ on: scope === 'pattern' }" @click="scope = 'pattern'" />
      <span>{{ t.batch.scope.pattern }}</span>
      <input
        v-model="pattern"
        class="input mono grow"
        :placeholder="t.batch.scope.patternPlaceholder"
        @focus="scope = 'pattern'"
      />
      <slot name="pattern-action" />
    </label>

    <!-- 模式的命中数在 SCAN 之前是未知的。不要编一个数字出来。 -->
    <p v-if="scope === 'pattern'" class="field-hint" style="grid-column: auto; margin-top: 4px">
      <template v-if="estimated !== null">
        <template v-for="(seg, i) in splitBold(t.batch.scope.estimated(estimated))" :key="i"><b v-if="seg.bold" class="num">{{ seg.text }}</b><template v-else>{{ seg.text }}</template></template>
      </template>
      <template v-else>
        {{ t.batch.scope.unknown }}
      </template>
    </p>
  </div>
</template>
