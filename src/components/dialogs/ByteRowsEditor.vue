<script setup lang="ts">
import Btn from '@/components/ui/Btn.vue'
import KeyBytesInput from './KeyBytesInput.vue'
import { MAX_INITIAL_ROWS, newInitialRow, type InitialRow } from '@/lib/keyCreation'
import { t } from '@/i18n'

/**
 * 可变行数的字节行编辑：每行是行号 + 若干 `KeyBytesInput` + 移除按钮，底下「添加一行」与提示。
 *
 * 新建 Key 的初始内容（KeyWriteDialog）与 Stream 追加消息（StreamAddDialog）共用。
 * 只管编辑，不管校验：判重、score、编码都在提交时由调用方做（`initialValue` / `streamFieldInputs`）。
 * 禁用交给外层的 `<fieldset disabled>`。行数上限是 `MAX_INITIAL_ROWS`，至少保留一行。
 */
const props = defineProps<{
  /** pair：字段 + 值（hash / stream）；member：一个成员格（list / set）；scored：成员 + score（zset） */
  shape: 'pair' | 'member' | 'scored'
  /** 添加按钮旁的说明 */
  hint: string
}>()
const rows = defineModel<InitialRow[]>({ required: true })
</script>

<template>
  <div class="keywrite-rows">
    <div v-for="(row, index) in rows" :key="row.id" class="keywrite-row">
      <span class="keywrite-idx">{{ index + 1 }}</span>
      <KeyBytesInput v-if="props.shape === 'pair'" v-model="row.field" :label="t.keyWrite.rows.fieldN(index + 1)" :placeholder="t.keyWrite.rows.field" />
      <KeyBytesInput
        v-model="row.value"
        :label="props.shape === 'pair' ? t.keyWrite.rows.valueN(index + 1) : t.keyWrite.rows.memberN(index + 1)"
        :placeholder="props.shape === 'pair' ? t.keyWrite.rows.value : t.keyWrite.rows.member"
      />
      <input
        v-if="props.shape === 'scored'"
        v-model="row.score"
        class="input mono num w-88"
        placeholder="score"
        :aria-label="`score ${index + 1}`"
      />
      <Btn
        variant="ghost"
        icon="x"
        icon-only
        size="sm"
        :title="t.keyWrite.rows.remove(index + 1)"
        :disabled="rows.length === 1"
        @click="rows.splice(index, 1)"
      />
    </div>
  </div>
  <div class="keywrite-rows-ft">
    <Btn size="sm" icon="plus" :disabled="rows.length >= MAX_INITIAL_ROWS" @click="rows.push(newInitialRow())">{{ t.keyWrite.rows.add }}</Btn>
    <span class="field-hint">{{ props.hint }}</span>
  </div>
</template>
