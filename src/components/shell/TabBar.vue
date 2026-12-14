<script setup lang="ts">
import { computed } from 'vue'
import CtxMenu from '@/components/ui/CtxMenu.vue'
import Icon from '@/components/ui/Icon.vue'
import Menu from '@/components/ui/Menu.vue'
import MenuItem from '@/components/ui/MenuItem.vue'
import TypeDot from '@/components/ui/TypeDot.vue'
import { useSessionsStore } from '@/stores/sessions'
import { useTabsStore, type TabKind } from '@/stores/tabs'
import { useUiStore } from '@/stores/ui'
import type { IconName } from '@/lib/icons'
import { isBinaryKey, keyLabel, type KeyId } from '@/lib/redisKey'
import { shortcutLabel } from '@/lib/shortcuts'
import { t } from '@/i18n'

/**
 * 标签栏。`+` 下拉是全部非 key 标签页的**唯一主入口** ——
 * 见 doc/frontend/tabs.md「入口：标签栏的 `+` 菜单」。
 * 在此之前 CLI、Monitor、订阅这些面板在原型里都画了却没有来路。
 */
const tabs = useTabsStore()
const sessions = useSessionsStore()
const ui = useUiStore()

const KIND_ICON: Record<TabKind, IconName> = {
  key: 'key',
  browser: 'list-tree',
  cli: 'terminal',
  monitor: 'activity',
  pubsub: 'bell',
  memory: 'chart',
}

/**
 * 新标签页的作用域：侧栏当前选中节点向上找最近的 DB；
 * 没有选中时用最后一个活跃会话。防的是在 A 连接的上下文里开出连到 B 的 CLI ——
 * 这类误操作在只读/生产库场景下代价很高，事后还很难发现。
 */
const scopeSessionId = computed(
  () => sessions.selected?.sessionId ?? sessions.activeSessionId ?? null,
)
const scopeSession = computed(() =>
  scopeSessionId.value ? sessions.sessions.get(scopeSessionId.value) ?? null : null,
)
const scopeText = computed(() =>
  scopeSessionId.value ? tabs.scopeLabel(scopeSessionId.value) : t.shell.notConnected,
)

/** key 标签页的悬停提示：key 名（二进制的注明）、完整作用域，预览页再加一行说明。 */
function keyTabTitle(key: KeyId, sessionId: string, preview: boolean | undefined): string {
  const name = isBinaryKey(key) ? t.common.binaryKeyDetail(keyLabel(key)) : keyLabel(key)
  const lines = [name, tabs.scopeLabel(sessionId)]
  if (preview) lines.push(t.shell.tab.previewHint)
  return lines.join('\n')
}

function requireScope(): string | null {
  const sessionId = scopeSessionId.value
  if (!sessionId) ui.notify('warn', t.shell.openDbFirst)
  return sessionId
}

function openTab(kind: Exclude<TabKind, 'key'>) {
  const sessionId = requireScope()
  if (sessionId) tabs.open({ kind, sessionId })
}

/**
 * 导入 / 导出是对话框不是标签页，但作用域与新标签页同一个（菜单底部写着）。
 * 从这里导出没有更具体的范围，预填 `*` = 整个 DB，模式框里可以改。
 * 更窄的范围从树的右键或 Key 浏览器的勾选条进来，见 doc/frontend/import-export.md「入口」。
 */
function openExport() {
  const sessionId = requireScope()
  if (sessionId) ui.openExport({ sessionId, keys: [], pattern: '*', scope: 'pattern' })
}

function openImport() {
  const sessionId = requireScope()
  if (sessionId) ui.openImport({ sessionId })
}
</script>

<template>
  <div class="tabbar">
    <div class="tabstrip">
      <CtxMenu v-for="tab in tabs.tabs" :key="tab.id" :width="204">
        <template #trigger>
          <div
            class="tab"
            :class="{ 'is-active': tab.id === tabs.activeId, 'is-preview': tab.preview }"
            :title="
              tab.kind === 'key'
                ? keyTabTitle(tab.key!, tab.sessionId, tab.preview)
                : `${tabs.kindLabel(tab)} · ${tabs.scopeLabel(tab.sessionId)}`
            "
            @click="tabs.activate(tab.id)"
            @dblclick="tabs.promote(tab.id)"
            @mouseup.middle="tabs.close(tab.id)"
          >
            <TypeDot v-if="tab.kind === 'key'" :type="tab.keyType" />
            <Icon v-else :name="KIND_ICON[tab.kind]" :size="12" />

            <!-- key 标签显示 key 名；其余显示 `类型 · 作用域`。
                 截断时先压作用域、保住类型词：`CLI · analytics-se…` 可读，`Key 浏览…` 不可读。 -->
            <span v-if="tab.kind === 'key'" class="tab-name">{{ keyLabel(tab.key!) }}</span>
            <template v-else>
              <span class="tab-kind">{{ tabs.kindLabel(tab) }}</span>
              <span class="tab-scope">· {{ tabs.shortScope(tab.sessionId) }}</span>
            </template>

            <button class="tab-x" :title="t.shell.tab.close" @click.stop="tabs.close(tab.id)">
              <Icon name="x" :size="12" />
            </button>
          </div>
        </template>

        <MenuItem v-if="tab.preview" icon="plug" @select="tabs.promote(tab.id)">
          {{ t.shell.tab.keepOpen }}
        </MenuItem>
        <MenuItem icon="x" :shortcut="shortcutLabel('closeTab')" @select="tabs.close(tab.id)">{{ t.common.close }}</MenuItem>
        <MenuItem icon="minus" @select="tabs.closeOthers(tab.id)">{{ t.shell.tab.closeOthers }}</MenuItem>
        <MenuItem icon="chevron-right" @select="tabs.closeRight(tab.id)">{{ t.shell.tab.closeRight }}</MenuItem>
        <div class="menu-sep" />
        <MenuItem icon="trash" danger @select="tabs.closeAll()">{{ t.shell.tab.closeAll }}</MenuItem>
      </CtxMenu>
    </div>

    <Menu align="start" :width="252">
      <template #trigger>
        <button class="btn btn-ghost btn-icon btn-sm tabadd" :title="t.shell.newTab.title">
          <Icon name="plus" :size="16" />
        </button>
      </template>

      <div class="menu-cap">{{ t.shell.newTab.title }}</div>
      <MenuItem icon="list-tree" :shortcut="shortcutLabel('newKeyBrowser')" @select="openTab('browser')">
        {{ t.shell.newTab.browser }}
      </MenuItem>
      <MenuItem icon="terminal" :shortcut="shortcutLabel('newCli')" @select="openTab('cli')">{{ t.shell.newTab.cli }}</MenuItem>
      <MenuItem icon="activity" @select="openTab('monitor')">{{ t.shell.newTab.monitor }}</MenuItem>
      <MenuItem icon="bell" @select="openTab('pubsub')">{{ t.shell.newTab.pubsub }}</MenuItem>
      <div class="menu-sep" />
      <MenuItem icon="chart" @select="openTab('memory')">{{ t.shell.newTab.memory }}</MenuItem>
      <div class="menu-sep" />
      <MenuItem icon="download" @select="openExport">{{ t.common.export }}</MenuItem>
      <!-- 只读连接下只有导入需要置灰：浏览器、Monitor、订阅、内存分析、导出都是读操作 -->
      <MenuItem
        icon="upload"
        :disabled="!!scopeSession?.readonly"
        :title="scopeSession?.readonly ? t.common.importReadonly : undefined"
        @select="openImport"
      >
        {{ t.shell.newTab.import }}
      </MenuItem>

      <div class="menu-foot">
        <span>{{ t.shell.newTab.scope }}</span>
        <span class="mono clip">{{ scopeText }}</span>
      </div>
    </Menu>

    <div class="tabtools">
      <button class="btn btn-ghost btn-icon btn-sm" :title="t.shell.splitViewSoon" disabled>
        <Icon name="panel-left" :size="16" />
      </button>
    </div>
  </div>
</template>
