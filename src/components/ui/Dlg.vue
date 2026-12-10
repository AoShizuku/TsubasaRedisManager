<script setup lang="ts">
/**
 * 对话框外壳。外观自绘，焦点陷阱 / ESC 关闭 / 滚动锁定 / aria 交给 reka-ui。
 * 这几件事自己写十有八九写不对，是引入 reka-ui 的主要理由。
 */
import { DialogContent, DialogDescription, DialogOverlay, DialogPortal, DialogRoot, DialogTitle } from 'reka-ui'
import Icon from './Icon.vue'
import { t } from '@/i18n'

withDefaults(
  defineProps<{
    title: string
    description?: string
    width?: number
    /** 正在提交时禁止点遮罩关闭，避免半途中断写操作 */
    busy?: boolean
    /**
     * 里面有 `position: fixed` 的浮层（Monaco 的悬停、补全、右键菜单）：不用 transform 居中。
     * transform 会让对话框成为 fixed 元素的定位参照，浮层按视口坐标摆放就偏到对话框外面去了。
     */
    fixedLayers?: boolean
  }>(),
  { width: 560 },
)

const open = defineModel<boolean>('open', { required: true })
</script>

<template>
  <DialogRoot v-model:open="open">
    <DialogPortal>
      <DialogOverlay class="scrim" />
      <DialogContent
        class="dlg"
        :class="{ 'is-fixed-host': fixedLayers }"
        :style="{ width: `${width}px` }"
        @interact-outside="busy && $event.preventDefault()"
        @escape-key-down="busy && $event.preventDefault()"
      >
        <div class="dlg-hd">
          <div class="grow">
            <DialogTitle as="h3">{{ title }}</DialogTitle>
            <DialogDescription v-if="description" as="p">{{ description }}</DialogDescription>
          </div>
          <button class="btn btn-ghost btn-icon btn-sm" :title="t.common.close" :disabled="busy" @click="open = false">
            <Icon name="x" :size="16" />
          </button>
        </div>

        <slot name="tabs" />

        <div class="dlg-body">
          <slot />
        </div>

        <div v-if="$slots.footer" class="dlg-ft">
          <slot name="footer" />
        </div>
      </DialogContent>
    </DialogPortal>
  </DialogRoot>
</template>
