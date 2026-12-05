<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import Btn from '@/components/ui/Btn.vue'
import Icon from '@/components/ui/Icon.vue'
import Pop from '@/components/ui/Pop.vue'
import Seg from '@/components/ui/Seg.vue'
import Sw from '@/components/ui/Sw.vue'
import Tip from '@/components/ui/Tip.vue'
import KeyTree from './KeyTree.vue'
import { deleteKeys } from '@/api/redis'
import { searchBoxBrowserPattern } from '@/lib/keyTree'
import { useConnectionsStore } from '@/stores/connections'
import { useSessionsStore } from '@/stores/sessions'
import { useSettingsStore } from '@/stores/settings'
import { useTabsStore } from '@/stores/tabs'
import { useUiStore } from '@/stores/ui'
import { isBinaryKey, keyLabel, type KeyId } from '@/lib/redisKey'
import { t } from '@/i18n'

const connections = useConnectionsStore()
const sessions = useSessionsStore()
const settings = useSettingsStore()
const tabs = useTabsStore()
const ui = useUiStore()

const search = ref('')
const active = computed(() => sessions.activeSession)
/** 前缀作用域 chip（doc/frontend/key-tree.md「文件夹内搜索与前缀权威」）：直接读会话状态，右键「在此搜索」设置、× 清除。 */
const scope = computed(() => active.value?.searchScope ?? null)

/* 搜索走「扫到底」的 search_keys 任务（doc/frontend/key-tree.md「搜索」）：非空输入启动
   任务、key 流式并入树；清空输入的分流在 store 里 —— 有前缀作用域就是
   「扫描此前缀」的搜索态，没有才回浏览态重扫。`*词*` 包裹与精确命中探测
   也都在 store 里。防抖 260ms —— 再短会在连打时反复起任务又取消。 */
let searchTimer: number | undefined
/** 程序化回填搜索框（切会话恢复词）不触发任务 —— 只有用户输入才触发。 */
let restoring = false
watch(search, (value) => {
  if (restoring) {
    restoring = false
    return
  }
  window.clearTimeout(searchTimer)
  const session = active.value
  if (!session) return
  searchTimer = window.setTimeout(() => {
    void sessions.startSearch(session.id, value)
  }, 260)
})

/** 切会话：取消上一个会话进行中的搜索任务（doc/frontend/key-tree.md「取消时机」之一 ——
    看不见的会话不该继续烧服务端），再把搜索框恢复成新会话自己的词。
    恢复的是原词而不是拼好的 pattern：作用域 chip 从会话状态直接渲染，
    回填整个 pattern 会把前缀重复一遍。 */
watch(
  () => active.value?.id,
  (_now, prev) => {
    window.clearTimeout(searchTimer)
    if (prev) sessions.cancelSearch(prev)
    const restored = active.value?.searchQuery ?? ''
    if (restored !== search.value) {
      restoring = true
      search.value = restored
    }
  },
)

/** 搜索框尾部「在 Key 浏览器中查看」：只在搜索态出现。模式按输入框此刻的内容重算而不读
    session.pattern —— 防抖窗口里后者还是旧词的模式，理由见 searchBoxBrowserPattern。
    tooltip 显示的与点下去打开的是同一个值。 */
const browserPattern = computed(() => {
  const session = active.value
  if (!session || session.searchStatus === 'idle') return null
  return searchBoxBrowserPattern(session.searchScope, session.separator, search.value)
})

/** 不自动开分析模式、不按内存排序：analysisMode 是全局设置，会带到之后所有 Key 浏览器。 */
function openSearchInBrowser() {
  const session = active.value
  const pattern = browserPattern.value
  if (!session || pattern === null) return
  tabs.open({ kind: 'browser', sessionId: session.id, pattern })
}

/** 清 chip 之后怎么走（词还在→全局搜；词空→回浏览态）由 store 定夺。 */
function clearScope() {
  if (active.value) void sessions.clearSearchScope(active.value.id)
}

/** 空输入框里按 Backspace = 摘掉前缀 chip，与常见 token 输入框的习惯一致。 */
function onSearchKeydown(event: KeyboardEvent) {
  if (event.key === 'Backspace' && !search.value && scope.value) clearScope()
}

/* 窗口隐藏时暂停搜索任务、可见时恢复（doc/frontend/key-tree.md「取消时机」）。暂停不是取消：
   后端在页间等待，恢复后从当前游标继续。 */
function onVisibilityChange() {
  sessions.setSearchTasksPaused(document.hidden)
}
onMounted(() => document.addEventListener('visibilitychange', onVisibilityChange))
onBeforeUnmount(() => document.removeEventListener('visibilitychange', onVisibilityChange))

const modeOptions = computed(() => [
  { value: 'tree', label: t.sidebar.modes.tree, icon: 'list-tree' as const },
  { value: 'list', label: t.sidebar.modes.list, icon: 'list' as const },
])

async function onDeleteKey(sessionId: string, key: KeyId) {
  const session = sessions.sessions.get(sessionId)
  if (session?.readonly) {
    ui.notify('warn', t.sidebar.deleteKey.readonly)
    return
  }
  if (settings.state.confirmDelete) {
    const ok = await ui.confirm({
      title: t.sidebar.deleteKey.title,
      body: t.sidebar.deleteKey.body,
      detail: isBinaryKey(key) ? t.sidebar.deleteKey.binaryDetail(keyLabel(key)) : keyLabel(key),
      confirmText: t.common.delete,
      danger: true,
    })
    if (!ok) return
  }
  try {
    await deleteKeys(sessionId, [key])
    sessions.forgetKey(sessionId, key)
    const tab = tabs.findKeyTab(sessionId, key)
    if (tab) tabs.close(tab.id)
    ui.notify('ok', t.common.deleted)
  } catch (error) {
    ui.notifyError(error, t.common.deleteFailed)
  }
}
</script>

<template>
  <aside class="side">
    <div class="side-hd">
      <span class="t">{{ t.sidebar.connections }}</span>
      <span class="spacer" />
      <Tip :text="t.sidebar.newConnection">
        <Btn variant="ghost" size="sm" icon="plus" icon-only @click="ui.openConnectionDialog()" />
      </Tip>
      <Tip :text="t.sidebar.reloadConnections">
        <Btn variant="ghost" size="sm" icon="refresh" icon-only @click="connections.refresh()" />
      </Tip>
    </div>

    <div class="side-search">
      <div class="input-wrap" :class="{ 'has-side-browse': browserPattern !== null }">
        <span class="lead"><Icon name="search" :size="12" /></span>
        <!-- 前缀作用域 chip：前缀是 key 路径的一部分 → 等宽字体；
             作用域是过滤器不是危险物 → accent 一族，红色只留给危险。 -->
        <span v-if="scope" class="side-scope" :title="`${scope}${active?.separator ?? ':'}`">
          <span class="t">{{ scope }}{{ active?.separator ?? ':' }}</span>
          <button class="x" type="button" :title="t.sidebar.search.clearScope" @click="clearScope">
            <Icon name="x" :size="12" />
          </button>
        </span>
        <input
          v-model="search"
          class="input"
          type="search"
          :placeholder="active ? (scope ? t.sidebar.search.placeholderInPrefix : t.sidebar.search.placeholderInDb(active.db)) : t.sidebar.search.placeholderNoDb"
          :disabled="!active"
          @keydown="onSearchKeydown"
        />
        <!-- 带走的是一个过滤器，不是危险操作 → 幽灵按钮 + accent 一族，红色只留给危险 -->
        <span v-if="browserPattern !== null" class="trail">
          <Tip>
            <button
              class="side-browse"
              type="button"
              :aria-label="t.sidebar.viewInBrowser"
              @click="openSearchInBrowser"
            >
              <Icon name="list-tree" :size="12" />
            </button>
            <template #content>
              {{ t.sidebar.viewInBrowser }}
              <span class="tip-pattern">{{ browserPattern }}</span>
            </template>
          </Tip>
        </span>
      </div>

      <Pop :width="264" align="end">
        <template #trigger>
          <Btn variant="ghost" icon="filter" icon-only :title="t.sidebar.scanOptions.title" />
        </template>
        <template #default>
          <div class="pop-hd">{{ t.sidebar.scanOptions.title }}</div>
          <div class="pop-body">
            <div class="field" style="grid-template-columns: 84px minmax(0, 1fr)">
              <label>SCAN COUNT</label>
              <div class="field-ctl">
                <input v-model.number="settings.state.scanCount" class="input w-88" type="number" min="10" step="10" />
                <span class="muted" style="font-size: var(--fs-11)">{{ t.sidebar.scanOptions.perBatch }}</span>
              </div>
            </div>
            <div class="field" style="grid-template-columns: 84px minmax(0, 1fr)">
              <label>{{ t.sidebar.scanOptions.treeNodeLimit }}</label>
              <div class="field-ctl">
                <input v-model.number="settings.state.treeNodeLimit" class="input w-88" type="number" min="1000" step="1000" />
              </div>
            </div>
            <div class="pop-opt">
              <Sw v-model="settings.state.indentGuides" size="sm" />
              <span>{{ t.sidebar.scanOptions.indentGuides }}</span>
            </div>
            <div class="pop-opt" :title="t.sidebar.scanOptions.treeTtlCost">
              <Sw v-model="settings.state.treeTtl" size="sm" />
              <span>{{ t.sidebar.scanOptions.treeTtl }}</span>
            </div>
          </div>
          <div class="pop-note">
            {{ t.sidebar.scanOptions.note }}
            <span class="cmd">SCAN cursor MATCH {{ active?.pattern || '*' }} COUNT {{ settings.state.scanCount }}</span>
          </div>
        </template>
      </Pop>
    </div>

    <div class="side-modes">
      <Seg v-model="settings.state.defaultTreeMode" :options="modeOptions" />
      <!-- 紧凑开关放在这里而不是漏斗弹层里：它的效果需要"开一下关一下对比"
           才能理解，藏进弹层会让对比成本变高。 -->
      <Tip :text="t.sidebar.compactPaths">
        <Btn
          variant="ghost"
          size="sm"
          icon="arrow-down-up"
          icon-only
          :active="settings.state.compactPaths"
          :disabled="settings.state.defaultTreeMode === 'list'"
          @click="settings.state.compactPaths = !settings.state.compactPaths"
        />
      </Tip>
      <span class="spacer" />
      <Tip :text="t.sidebar.rescanDb">
        <Btn
          variant="ghost"
          size="sm"
          icon="refresh"
          icon-only
          :disabled="!active"
          @click="active && sessions.rescan(active.id)"
        />
      </Tip>
    </div>

    <KeyTree @delete-key="onDeleteKey" />

    <div class="side-ft">
      <Btn variant="ghost" size="sm" icon="plus" @click="ui.openConnectionDialog()">{{ t.sidebar.newConnection }}</Btn>
      <span class="spacer" />
      <Tip :text="t.sidebar.settings">
        <Btn variant="ghost" size="sm" icon="settings" icon-only @click="ui.openSettings()" />
      </Tip>
    </div>
  </aside>
</template>
