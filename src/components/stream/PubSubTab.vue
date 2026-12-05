<script setup lang="ts">
import { computed, ref } from 'vue'
import Btn from '@/components/ui/Btn.vue'
import Seg from '@/components/ui/Seg.vue'
import VirtualTable, { type Column } from '@/components/ui/VirtualTable.vue'
import { useTaskStream } from './useTaskStream'
import { startSubscription } from '@/api/redis'
import { t } from '@/i18n'
import { useTabsStore, type Tab } from '@/stores/tabs'
import { useUiStore } from '@/stores/ui'
import type { SubscriptionKind } from '@/types/ipc'

const props = defineProps<{ tab: Tab }>()
const tabs = useTabsStore()
const ui = useUiStore()

interface Message {
  id: number
  channel: string
  pattern: string | null
  message: string
}

let messageId = 0

const stream = useTaskStream<Message>({
  limit: 3000,
  map: (item) =>
    item.type === 'pubSubMessage'
      ? {
          id: (messageId += 1),
          channel: item.channel,
          pattern: item.pattern,
          message: item.message,
        }
      : null,
})

const kind = ref<SubscriptionKind>('subscribe')
const targets = ref('')

const kindOptions = computed(() => [
  { value: 'subscribe', label: t.tools.pubsub.kind.channel },
  { value: 'psubscribe', label: t.tools.pubsub.kind.pattern },
])

const columns = computed<Column[]>(() => [
  { key: 'channel', label: t.tools.pubsub.columns.channel, width: 220 },
  { key: 'pattern', label: t.tools.pubsub.columns.pattern, width: 160 },
  { key: 'message', label: t.tools.pubsub.columns.message, grow: true },
])

const rows = computed(() => stream.rows.value)

function parseTargets(): string[] {
  return targets.value
    .split(/[\s,]+/)
    .map((value) => value.trim())
    .filter(Boolean)
}

async function subscribe() {
  const list = parseTargets()
  if (!list.length) {
    ui.notify('warn', kind.value === 'subscribe' ? t.tools.pubsub.needChannel : t.tools.pubsub.needPattern)
    return
  }
  await stream.start(() =>
    startSubscription(props.tab.sessionId, {
      kind: kind.value,
      channels: kind.value === 'subscribe' ? list : [],
      patterns: kind.value === 'psubscribe' ? list : [],
    }),
  )
}
</script>

<template>
  <div class="toolbar">
    <Seg v-model="kind" :options="kindOptions" :class="{ 'is-hidden': stream.running.value }" />
    <input
      v-model="targets"
      class="input mono grow"
      style="max-width: 420px"
      :placeholder="kind === 'subscribe' ? 'news, orders:created' : 'orders:*'"
      :disabled="stream.running.value"
      @keydown.enter="subscribe"
    />
    <Btn v-if="!stream.running.value" size="sm" variant="primary" icon="bell" @click="subscribe">
      {{ t.tools.pubsub.subscribe }}
    </Btn>
    <Btn v-else size="sm" variant="danger" icon="ban" @click="stream.stop()">{{ t.tools.pubsub.unsubscribe }}</Btn>
    <Btn size="sm" icon="rotate-ccw" @click="stream.clear()">{{ t.tools.clear }}</Btn>

    <span class="spacer" />
    <span class="muted mono" style="font-size: var(--fs-11)">
      {{ tabs.scopeLabel(tab.sessionId) }}
    </span>
    <span class="muted num" style="font-size: var(--fs-11)">
      {{ t.tools.pubsub.count(rows.length) }}
    </span>
  </div>

  <div v-if="!stream.running.value && !rows.length" class="emptyline">
    <span>{{ t.tools.pubsub.empty }}</span>
  </div>

  <VirtualTable
    v-else
    :rows="rows"
    :columns="columns"
    :row-key="(row) => row.id"
    :selected-key="null"
  >
    <template #channel="{ row }"><span class="k">{{ row.channel }}</span></template>
    <template #pattern="{ row }"><span class="v">{{ row.pattern ?? '—' }}</span></template>
    <template #message="{ row }"><span class="v">{{ row.message }}</span></template>
  </VirtualTable>
</template>
