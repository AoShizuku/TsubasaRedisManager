<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import Btn from '@/components/ui/Btn.vue'
import Icon from '@/components/ui/Icon.vue'
import Tip from '@/components/ui/Tip.vue'
import Menu from '@/components/ui/Menu.vue'
import MenuItem from '@/components/ui/MenuItem.vue'
import TypeChip from '@/components/ui/TypeChip.vue'
import TtlChip from './TtlChip.vue'
import MarkedText from '@/components/ui/MarkedText.vue'
import StringViewer from './viewers/StringViewer.vue'
import HllViewer from './viewers/HllViewer.vue'
import HashViewer from './viewers/HashViewer.vue'
import ListViewer from './viewers/ListViewer.vue'
import SetViewer from './viewers/SetViewer.vue'
import ZSetViewer from './viewers/ZSetViewer.vue'
import StreamViewer from './viewers/StreamViewer.vue'
import JsonViewer from './viewers/JsonViewer.vue'
import { useKeyMeta } from './useKeyMeta'
import { deleteKeys, renameKey } from '@/api/redis'
import { formatBytes } from '@/lib/format'
import { keyTypeSizeLabel } from '@/lib/keyTypes'
import { t } from '@/i18n'
import {
  isBinaryKey,
  keyIdBase64,
  keyIdText,
  keyLabel,
  keyLabelEscaped,
  textKeyId,
  type KeyId,
} from '@/lib/redisKey'
import { useSessionsStore } from '@/stores/sessions'
import { useSettingsStore } from '@/stores/settings'
import { useTabsStore } from '@/stores/tabs'
import { useUiStore } from '@/stores/ui'
import type { Tab } from '@/stores/tabs'

const props = defineProps<{ tab: Tab }>()

const sessions = useSessionsStore()
const settings = useSettingsStore()
const tabs = useTabsStore()
const ui = useUiStore()

const keyName = computed(() => props.tab.key ?? ('' as KeyId))
/** 显示用（doc/frontend/key-tree.md「二进制 key」）：身份不是显示文本 */
const label = computed(() => keyLabel(keyName.value))
const binary = computed(() => isBinaryKey(keyName.value))
/** 显示文本不是原文（二进制，或走了转义）：菜单另给「复制为 base64」 */
const escaped = computed(() => keyLabelEscaped(keyName.value))
const session = computed(() => sessions.sessions.get(props.tab.sessionId))
const readonly = computed(() => !!session.value?.readonly)

/* 是不是集群由后端自己判断 —— 它比前端更清楚这条连接的形态 */
const meta = useKeyMeta(props.tab.sessionId, keyName.value)

/** 视图自己的重载版本号：改完值让子组件整体重取，而不是各自维护脏状态。 */
const revision = ref(0)

/* ── 读数与服务端重同步（doc/frontend/ttl.md「倒计时在本地递减，不轮询服务端」）── */

/** 这个实例看的 key。重命名会改 `tab.key` 并让 MainArea 重挂，旧实例还在途的刷新不能拿新名字去记账。 */
const ownKey = keyName.value
let lastSyncAt = 0
/** 连续几次是倒计时归零触发的确认；别的刷新清零。 */
let expiryRechecks = 0
let expiryTimer: number | undefined

/**
 * 所有取元信息都走这里：顺带把「它还在不在」同步到树上（doc/frontend/key-tree.md「失效的 key 标灰」）。
 * 取失败不下结论 —— 连不上不等于 key 没了。
 */
async function refreshMeta(cause: 'expiry' | 'other' = 'other') {
  if (cause === 'other') expiryRechecks = 0
  lastSyncAt = performance.now()
  await meta.refresh()
  if (meta.error.value || props.tab.key !== ownKey) return
  sessions.markStale(props.tab.sessionId, ownKey, meta.missing.value)
}

/**
 * 本地倒计时归零（或服务端报 0）→ 去服务端确认一次，`-2` 就切到失效态。
 *
 * 延迟一点再问：`TTL` 是四舍五入的秒数，本地归零时服务端可能还剩不到 500ms，
 * 立刻问多半拿回一个 0，白跑一趟。连续次数封顶 —— 别的客户端反复 `EXPIRE key 1`
 * 时不该变成每秒一次的轮询，到顶后 chip 停在「已过期」，等下一次重同步。
 */
const EXPIRY_RECHECK_DELAY_MS = 600
const EXPIRY_RECHECK_LIMIT = 3

function onTtlExpired() {
  if (expiryTimer !== undefined || expiryRechecks >= EXPIRY_RECHECK_LIMIT) return
  expiryRechecks += 1
  expiryTimer = window.setTimeout(() => {
    expiryTimer = undefined
    void refreshMeta('expiry')
  }, EXPIRY_RECHECK_DELAY_MS)
}

/**
 * 窗口重新获得焦点：别的客户端可能趁这段时间改了它（PERSIST、EXPIRE、删掉）。
 * 只重取元信息，不递增 `revision` —— 表格的已加载页、滚动位置、编辑器内容都不动；
 * 值本身变了要看新的，仍然点刷新。来回快速切窗口时，刚同步过就不再发。
 * 只有活动标签页挂着（MainArea），所以这里天然只刷活动的那一个。
 */
const FOCUS_RESYNC_GAP_MS = 2000

function onWindowFocus(event: FocusEvent) {
  // focus 不冒泡，但别让哪天改成捕获阶段监听时，页内控件聚焦也算进来
  if (event.target !== window) return
  if (performance.now() - lastSyncAt < FOCUS_RESYNC_GAP_MS) return
  void refreshMeta()
}

onMounted(async () => {
  window.addEventListener('focus', onWindowFocus)
  await refreshMeta()
  // 标签页上的类型色点在打开时可能还是空的，元信息回来后补上
  if (meta.type.value) props.tab.keyType = meta.type.value
})

onBeforeUnmount(() => {
  window.removeEventListener('focus', onWindowFocus)
  window.clearTimeout(expiryTimer)
})

async function reload() {
  await refreshMeta()
  revision.value += 1
}

/**
 * 批量操作改的是一个范围，可能正好覆盖了这个 key —— 重取读数，
 * 否则 TTL chip 会一直显示批量执行之前的值。
 * 不调 `onChanged`：那会把预览页转正，而这次写入不是冲着这个 key 来的。
 */
watch(
  () => sessions.revisionOf(props.tab.sessionId),
  () => {
    void reload()
  },
)

/**
 * 写入成功后把预览页转正，并重取元信息（条数、内存、编码会跟着变）。
 *
 * 判据是"你对这个 key 动过手"：既然改了值、改了过期时间、重命名了，
 * 多半还要回来看它，不该被下一次单击顶掉。刷新按钮不算 —— 那只是看看。
 * 各视图的 `changed` / `changedInPlace` 只在写成功后才发，所以这里等价于"写入成功"。
 */
async function afterWrite() {
  tabs.promote(props.tab.id)
  await refreshMeta()
}

/**
 * 两个写后事件的区别只在视图要不要重挂：
 * `changed` 递增 `revision`，视图整体重取，加载过的页和滚动位置全丢；
 * `changedInPlace` 是视图已经就地改好了自己的表（Stream 的 XDEL / XADD、位图的 SETBIT），
 * 这里只转正、刷新元信息 —— 翻到第几页往往就是用户正在看的位置，重挂会把它扔掉。
 */
async function onChanged() {
  await afterWrite()
  revision.value += 1
}

async function onChangedInPlace() {
  await afterWrite()
}

const scope = computed(() => tabs.scopeLabel(props.tab.sessionId))
const sizeLabel = computed(() =>
  meta.size.value === null
    ? null
    : keyTypeSizeLabel(meta.type.value, meta.size.value, meta.json.value?.root ?? null),
)

/**
 * 复制的是显示文本（`keyLabel`）。显示文本不是原文时（二进制 key，或走了转义的文本 key）
 * 另有「复制为 base64」：转义写法贴到别处不能还原字节。
 */
async function copyKey(as: 'label' | 'base64' = 'label') {
  try {
    await navigator.clipboard.writeText(as === 'base64' ? keyIdBase64(keyName.value) : label.value)
    ui.notify('ok', as === 'base64' ? t.viewer.key.copiedBase64 : t.viewer.key.copiedName)
  } catch (error) {
    ui.notifyError(error, t.common.copyFailed)
  }
}

const renaming = ref(false)
const newName = ref('')

/**
 * 新名字是文本输入框。源是二进制 key 时**不预填**：预填 `keyLabel` 会把 `\xff`
 * 当成四个字面字符写进去。改名成二进制名不做（见 doc/frontend/key-tree.md「不做」）。
 */
function startRename() {
  newName.value = keyIdText(keyName.value) ?? ''
  renaming.value = true
}

async function commitRename() {
  const input = newName.value.trim()
  const target = textKeyId(input)
  if (!input || target === keyName.value) {
    renaming.value = false
    return
  }
  try {
    await renameKey(props.tab.sessionId, keyName.value, target)
    sessions.forgetKey(props.tab.sessionId, keyName.value)
    sessions.rememberKey(props.tab.sessionId, target, meta.type.value)
    props.tab.key = target
    renaming.value = false
    ui.notify('ok', t.viewer.key.renamed)
    await onChanged()
  } catch (error) {
    ui.notifyError(error, t.viewer.key.renameFailed)
  }
}

async function remove() {
  if (settings.state.confirmDelete) {
    const ok = await ui.confirm({
      title: t.common.deleteKeyTitle,
      body: t.common.deleteIrreversible,
      detail: binary.value ? t.common.binaryKeyDetail(label.value) : label.value,
      confirmText: t.common.delete,
      danger: true,
    })
    if (!ok) return
  }
  try {
    await deleteKeys(props.tab.sessionId, [keyName.value])
    sessions.forgetKey(props.tab.sessionId, keyName.value)
    tabs.close(props.tab.id)
    ui.notify('ok', t.common.deleted)
  } catch (error) {
    ui.notifyError(error, t.common.deleteFailed)
  }
}
</script>

<template>
  <template v-if="meta.missing.value">
    <!-- TTL 归零或 key 被删：切成失效状态，不要继续显示一张陈旧的表 -->
    <div class="emptystate">
      <Icon name="clock" :size="20" />
      <h3>{{ t.viewer.key.vanishedTitle }}</h3>
      <p class="mono selectable key-bin-pair">{{ label }}<span v-if="binary" class="key-bin">{{ t.common.binary }}</span></p>
      <p>{{ t.viewer.key.vanishedBody }}</p>
      <div style="margin-top: 16px; display: flex; gap: 8px">
        <Btn icon="refresh" @click="reload">{{ t.viewer.key.recheck }}</Btn>
        <Btn @click="tabs.close(tab.id)">{{ t.viewer.key.closeTab }}</Btn>
      </div>
    </div>
  </template>

  <template v-else>
    <div class="keyhdr">
      <div class="kh-main grow">
        <h2>
          <template v-if="renaming">
            <input
              v-model="newName"
              class="input mono"
              style="width: 320px"
              autofocus
              :placeholder="binary ? t.viewer.key.renamePlaceholder : undefined"
              @keydown.enter="commitRename"
              @keydown.esc="renaming = false"
              @blur="renaming = false"
            />
          </template>
          <template v-else>
            <span class="kname">{{ label }}</span>
            <span v-if="binary" class="key-bin">{{ t.common.binary }}</span>
          </template>
          <TypeChip :type="meta.type.value" />
          <!-- HLL 是 string 的子形态：类型徽标保持 STRING（类型色三处出现的规则
               不新增颜色），子形态用中性 tag 说明 -->
          <span v-if="meta.hll.value" class="tag">HyperLogLog</span>
        </h2>

        <!-- TTL 已经提升为右侧的控件，这一行不再重复它 -->
        <div class="keymeta">
          <span v-if="sizeLabel !== null"><MarkedText :text="sizeLabel" /></span>
          <span v-if="meta.hll.value">HLL <b>{{ meta.hll.value.encoding }}</b></span>
          <span v-if="meta.memory.value !== null"><b>{{ formatBytes(meta.memory.value) }}</b></span>
          <span v-if="meta.encoding.value">{{ t.viewer.key.encoding }} <b>{{ meta.encoding.value }}</b></span>
          <span v-if="meta.slot.value !== null">slot <b>{{ meta.slot.value }}</b></span>
          <span>{{ scope }}</span>
        </div>
      </div>

      <div class="kh-act">
        <TtlChip
          :session-id="tab.sessionId"
          :key-name="keyName"
          :ttl="meta.ttl.value"
          :readonly="readonly"
          @changed="meta.ttl.value = $event; tabs.promote(tab.id)"
          @expired="onTtlExpired"
        />
        <span class="vsep" />
        <Tip :text="t.common.refresh">
          <Btn variant="ghost" icon="refresh" icon-only @click="reload" />
        </Tip>
        <Tip :text="t.viewer.key.rename">
          <Btn variant="ghost" icon="pencil" icon-only :disabled="readonly" @click="startRename" />
        </Tip>
        <Tip :text="t.common.copyKeyName">
          <Btn variant="ghost" icon="copy" icon-only @click="copyKey()" />
        </Tip>
        <Menu align="end">
          <template #trigger><Btn variant="ghost" icon="more" icon-only :title="t.viewer.key.moreActions" /></template>
          <MenuItem icon="copy" @select="ui.openCloneKey(tab.sessionId, keyName)">{{ t.common.cloneKey }}</MenuItem>
          <MenuItem v-if="escaped" icon="copy" @select="copyKey('base64')">{{ t.common.copyBase64 }}</MenuItem>
        </Menu>
        <span class="vsep" />
        <Tip :text="readonly ? t.common.readonlyConnection : t.common.delete">
          <Btn variant="ghost" icon="trash" icon-only :disabled="readonly" @click="remove" />
        </Tip>
      </div>
    </div>

    <!-- HLL 在 StringViewer 之前分发：把一个 HLL 交给字符串编辑器，
         等于把"裸编辑保存即损坏"的路径重新打开 —— 位图模式的 SETBIT 也是那条路 -->
    <HllViewer
      v-if="meta.type.value === 'string' && meta.hll.value"
      :key="`hll-${revision}`"
      :session-id="tab.sessionId"
      :key-name="keyName"
      :readonly="readonly"
      @changed="onChanged"
    />
    <StringViewer
      v-else-if="meta.type.value === 'string'"
      :key="`string-${revision}`"
      v-model:mode="tab.stringMode"
      :session-id="tab.sessionId"
      :key-name="keyName"
      :readonly="readonly"
      @changed="onChanged"
      @changed-in-place="onChangedInPlace"
    />
    <HashViewer
      v-else-if="meta.type.value === 'hash'"
      :key="`hash-${revision}`"
      :session-id="tab.sessionId"
      :key-name="keyName"
      :readonly="readonly"
      @changed="onChanged"
    />
    <ListViewer
      v-else-if="meta.type.value === 'list'"
      :key="`list-${revision}`"
      :session-id="tab.sessionId"
      :key-name="keyName"
      :total="meta.size.value"
      :readonly="readonly"
      @changed="onChanged"
    />
    <SetViewer
      v-else-if="meta.type.value === 'set'"
      :key="`set-${revision}`"
      :session-id="tab.sessionId"
      :key-name="keyName"
      :readonly="readonly"
      @changed="onChanged"
    />
    <ZSetViewer
      v-else-if="meta.type.value === 'zset'"
      :key="`zset-${revision}`"
      :session-id="tab.sessionId"
      :key-name="keyName"
      :total="meta.size.value"
      :readonly="readonly"
      @changed="onChanged"
    />
    <StreamViewer
      v-else-if="meta.type.value === 'stream'"
      :key="`stream-${revision}`"
      :session-id="tab.sessionId"
      :key-name="keyName"
      :readonly="readonly"
      @changed="onChanged"
      @changed-in-place="onChangedInPlace"
      @vanished="refreshMeta()"
    />
    <!-- JSON 的写都是就地更新（changedInPlace）：重挂会把视图退回默认、把树的展开丢掉。
         key 没了或不再是 JSON 时同 Stream 发 vanished -->
    <JsonViewer
      v-else-if="meta.type.value === 'json'"
      :key="`json-${revision}`"
      :session-id="tab.sessionId"
      :key-name="keyName"
      :readonly="readonly"
      :meta="meta.json.value"
      @changed-in-place="onChangedInPlace"
      @vanished="refreshMeta()"
    />
    <div v-else class="emptyline">
      <Icon name="loader" :size="16" />
      <span>{{ meta.loading.value ? t.viewer.reading : meta.error.value?.text ?? t.viewer.key.unknownType }}</span>
    </div>
  </template>
</template>
