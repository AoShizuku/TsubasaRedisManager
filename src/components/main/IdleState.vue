<script setup lang="ts">
import Btn from '@/components/ui/Btn.vue'
import Icon from '@/components/ui/Icon.vue'
import { formatRelativeTime } from '@/lib/format'
import { shortcutLabel } from '@/lib/shortcuts'
import { useConnectionsStore } from '@/stores/connections'
import { isOpenCancelled, useSessionsStore } from '@/stores/sessions'
import { useUiStore } from '@/stores/ui'
import { t } from '@/i18n'

/** 未选中任何实例时的主区。对应原型 01-main-idle.html。 */
const connections = useConnectionsStore()
const sessions = useSessionsStore()
const ui = useUiStore()

async function open(key: string) {
  try {
    await sessions.openConnection(key)
  } catch (error) {
    if (isOpenCancelled(error)) return
    ui.notifyError(error, t.shell.idle.connectFailed)
  }
}
</script>

<template>
  <div class="emptystate">
    <span class="emptystate-mark" />
    <h3>Tsubasa Redis Manager</h3>
    <p>{{ t.shell.idle.hint }}</p>

    <div v-if="connections.recentConnections.length" class="recent">
      <div class="cap">{{ t.shell.idle.recent }}</div>
      <ul>
        <li v-for="entry in connections.recentConnections" :key="entry.connection.key">
          <button @click="open(entry.connection.key)">
            <span class="cdot" :style="{ background: entry.connection.color || 'var(--fg-3)' }" />
            <span class="clip">{{ entry.connection.name }}</span>
            <span class="muted mono clip">{{ entry.connection.host }}:{{ entry.connection.port }}</span>
            <span v-if="entry.connection.readonly" class="tag tag-danger">{{ t.common.readonly }}</span>
            <span class="when">{{ formatRelativeTime(entry.at) }}</span>
          </button>
        </li>
      </ul>
    </div>

    <div v-else-if="!connections.items.length" class="recent">
      <div class="cap">{{ t.shell.idle.noConnections }}</div>
      <div style="padding: 8px">
        <Btn variant="primary" icon="plus" @click="ui.openConnectionDialog()">{{ t.common.newConnection }}</Btn>
      </div>
    </div>

    <div class="hintbar">
      <span><Icon name="plus" :size="12" /> {{ t.shell.newTab.title }}</span>
      <span><span class="kbd">{{ shortcutLabel('newKeyBrowser') }}</span> {{ t.shell.newTab.browser }}</span>
      <span><span class="kbd">{{ shortcutLabel('newCli') }}</span> {{ t.shell.newTab.cli }}</span>
    </div>
  </div>
</template>
