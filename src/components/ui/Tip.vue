
<script setup lang="ts">
import { TooltipContent, TooltipPortal, TooltipRoot, TooltipTrigger } from 'reka-ui'

/* 纯文案用 text；气泡里要混排数据（如等宽的模式串，doc/frontend/visual-language.md「等宽字体只给数据」）
   时改用 #content 插槽。 */
withDefaults(
  defineProps<{ text?: string; side?: 'top' | 'right' | 'bottom' | 'left'; delay?: number }>(),
  { text: '', side: 'bottom', delay: 400 },
)
</script>

<template>
  <TooltipRoot :delay-duration="delay">
    <TooltipTrigger as-child>
      <slot />
    </TooltipTrigger>
    <TooltipPortal>
      <TooltipContent class="tip" :side="side" :side-offset="6">
        <slot name="content">{{ text }}</slot>
      </TooltipContent>
    </TooltipPortal>
  </TooltipRoot>
</template>
