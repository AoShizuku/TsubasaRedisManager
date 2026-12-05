<script setup lang="ts">
import Btn from '@/components/ui/Btn.vue'
import Icon from '@/components/ui/Icon.vue'
import { t } from '@/i18n'

/** 集合类视图共用的工具条：值内搜索、加载进度、加载更多、新增。 */
withDefaults(
  defineProps<{
    loaded: number
    total?: number | null
    complete: boolean
    loading: boolean
    readonly: boolean
    /** List 没有服务端的成员过滤命令，那里就别摆一个搜不了的框 */
    searchable?: boolean
    /** 缺省是通用的「搜索」。不写成 props 默认值：默认值在定义时求值，切换语言后不会变 */
    searchPlaceholder?: string
    addLabel: string
  }>(),
  { searchable: true },
)

const emit = defineEmits<{ search: [value: string]; loadMore: []; add: [] }>()
const search = defineModel<string>('search', { default: '' })

let timer: number | undefined
function onInput() {
  window.clearTimeout(timer)
  timer = window.setTimeout(() => emit('search', search.value.trim()), 260)
}
</script>

<template>
  <div class="toolbar">
    <div v-if="searchable" class="input-wrap" style="max-width: 280px">
      <span class="lead"><Icon name="search" :size="12" /></span>
      <!-- 值内搜索走 SCAN 的 MATCH，和侧栏的全局搜索是两回事 -->
      <input
        v-model="search"
        class="input"
        type="search"
        :placeholder="searchPlaceholder ?? t.viewer.toolbar.search"
        @input="onInput"
      />
    </div>

    <span class="muted num" style="font-size: var(--fs-11)">
      {{ total != null ? t.viewer.toolbar.loadedOf(loaded, total) : t.viewer.toolbar.loaded(loaded) }}
    </span>

    <Btn
      v-if="!complete"
      size="sm"
      :icon="loading ? 'loader' : 'chevron-down'"
      :disabled="loading"
      @click="emit('loadMore')"
    >
      {{ loading ? t.common.loading : t.common.loadMore }}
    </Btn>

    <span class="spacer" />
    <Btn
      size="sm"
      icon="plus"
      :disabled="readonly"
      :title="readonly ? t.common.readonlyConnection : undefined"
      @click="emit('add')"
    >
      {{ addLabel }}
    </Btn>
  </div>
</template>
