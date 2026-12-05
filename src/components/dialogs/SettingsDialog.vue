<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import Btn from '@/components/ui/Btn.vue'
import Dlg from '@/components/ui/Dlg.vue'
import Icon from '@/components/ui/Icon.vue'
import MarkedText from '@/components/ui/MarkedText.vue'
import Seg from '@/components/ui/Seg.vue'
import Sw from '@/components/ui/Sw.vue'
import { checkUpdate, getFonts, openExternal, openLicenses, runFormatter } from '@/api/native'
import { isImplemented } from '@/lib/codec'
import { CODECS, CONCLUSION_LABEL } from '@/lib/codecs'
import { base64FromText } from '@/lib/redisValue'
import { useConnectionsStore } from '@/stores/connections'
import { useSettingsStore } from '@/stores/settings'
import { useUiStore, type SettingsSection } from '@/stores/ui'
import type { IconName } from '@/lib/icons'
import type { UpdateCheckResult } from '@/types/ipc'
import { languageOptions, t } from '@/i18n'

const settings = useSettingsStore()
const connections = useConnectionsStore()
const ui = useUiStore()

/** 导航项。名字在渲染时按 key 取（`settings.sections`），表里不存文案。 */
const SECTIONS: Array<{ key: SettingsSection; icon: IconName }> = [
  { key: 'general', icon: 'sliders' },
  { key: 'appearance', icon: 'palette' },
  { key: 'editor', icon: 'file-text' },
  { key: 'security', icon: 'shield' },
  { key: 'viewer', icon: 'braces' },
  { key: 'formatter', icon: 'wand' },
  { key: 'shortcuts', icon: 'keyboard' },
  { key: 'about', icon: 'info' },
]

const open = computed({
  get: () => ui.settingsDialog.open,
  set: (value: boolean) => {
    if (!value) ui.closeSettings()
  },
})

const section = computed({
  get: () => ui.settingsDialog.section,
  set: (value: SettingsSection) => {
    ui.settingsDialog = { ...ui.settingsDialog, section: value }
  },
})

/* vite.config.ts 从 tauri.conf.json 注入 */
const version = __APP_VERSION__

/**
 * 「关于」里列出的主要第三方组件。
 *
 * 完整清单有 654 项，在随程序分发的 THIRD_PARTY_LICENSES.txt 里（「查看全文」
 * 打开的就是它）。这里只挑用户可能想知道的：界面框架、编辑器、协议实现。
 * 许可证标识符照抄各自 manifest 里声明的，别凭印象写 —— redis-rs 是
 * BSD-3-Clause 不是 MIT，这正是清单曾经写错的地方。
 */
const CREDITS = [
  { name: 'Vue', license: 'MIT' },
  { name: 'Tauri', license: 'Apache-2.0 OR MIT' },
  { name: 'Monaco Editor', license: 'MIT' },
  { name: 'reka-ui', license: 'MIT' },
  { name: 'Lucide', license: 'ISC' },
  { name: 'redis-rs', license: 'BSD-3-Clause' },
  { name: 'russh', license: 'Apache-2.0' },
  { name: 'rustls', license: 'Apache-2.0 OR ISC OR MIT' },
]

async function showLicenses() {
  try {
    await openLicenses()
  } catch (error) {
    ui.notifyError(error, t.settings.about.openLicensesFailed)
  }
}

const densityOptions = computed(() => [
  { value: 'compact', label: t.settings.appearance.densities.compact },
  { value: 'standard', label: t.settings.appearance.densities.standard },
  { value: 'cozy', label: t.settings.appearance.densities.cozy },
])

/* 「跟随系统」注明此刻判定出的语言；选项文案随界面语言变，所以是 computed */
const languageChoices = computed(() => languageOptions(globalThis.navigator?.language))

const treeModeOptions = computed(() => [
  { value: 'tree', label: t.settings.appearance.modes.tree },
  { value: 'list', label: t.settings.appearance.modes.list },
])

/* 字体候选来自系统枚举，第一次打开外观分组时才去取 —— 这是个不便宜的调用 */
watch(
  () => [open.value, section.value] as const,
  async ([isOpen, current]) => {
    if (!isOpen || current !== 'appearance' || settings.fontCandidates.length) return
    try {
      settings.fontCandidates = await getFonts()
    } catch {
      settings.fontCandidates = []
    }
  },
)

/* ── 格式化器试运行 ── */
const formatterSample = ref('{"hello":"world"}')
const formatterResult = ref<{ ok: boolean; text: string; preview: string } | null>(null)
const formatterBusy = ref(false)

async function testFormatter() {
  formatterBusy.value = true
  formatterResult.value = null
  try {
    const result = await runFormatter({
      command: settings.state.formatterCommand,
      params: settings.state.formatterParams || null,
      valueBase64: base64FromText(formatterSample.value),
      timeoutMs: settings.state.formatterTimeoutMs,
      maxOutputBytes: settings.state.formatterMaxOutputBytes,
    })
    formatterResult.value = {
      ok: !result.timedOut && (result.statusCode ?? 0) === 0,
      text: result.stdout || result.stderr || t.settings.formatter.noOutput,
      preview: result.previewCommand,
    }
  } catch (error) {
    const fault = ui.notifyError(error, t.settings.formatter.runFailed)
    formatterResult.value = { ok: false, text: fault.text, preview: '' }
  } finally {
    formatterBusy.value = false
  }
}

/* ── 更新检查 ── */
const update = ref<UpdateCheckResult | null>(null)
const updateBusy = ref(false)

async function doCheckUpdate() {
  updateBusy.value = true
  try {
    update.value = await checkUpdate({
      endpoint: settings.state.updateEndpoint || null,
      currentVersion: null,
    })
  } catch (error) {
    ui.notifyError(error, t.settings.update.checkFailed)
  } finally {
    updateBusy.value = false
  }
}

async function resetAll() {
  const ok = await ui.confirm({
    title: t.settings.reset.confirmTitle,
    body: t.settings.reset.confirmBody,
    confirmText: t.settings.reset.confirm,
    danger: true,
  })
  if (ok) {
    settings.reset()
    ui.notify('ok', t.settings.reset.done)
  }
}
</script>

<template>
  <Dlg v-model:open="open" :title="t.settings.title" :width="860">
    <div class="dlg-split" style="height: 560px">
      <nav class="set-nav">
        <button
          v-for="item in SECTIONS"
          :key="item.key"
          class="set-nav-item"
          :class="{ 'is-active': section === item.key }"
          @click="section = item.key"
        >
          <Icon :name="item.icon" :size="16" />
          {{ t.settings.sections[item.key] }}
        </button>
      </nav>

      <div class="set-body">
        <!-- ── 通用 ── -->
        <template v-if="section === 'general'">
          <h3>{{ t.settings.sections.general }}</h3>
          <p class="lead">{{ t.settings.general.lead }}</p>
          <div class="set-group">
            <div class="srow">
              <div class="srow-txt">
                <b>SCAN COUNT</b>
                <p>{{ t.settings.general.scanCountHint }}</p>
              </div>
              <div class="srow-ctl">
                <input v-model.number="settings.state.scanCount" class="input w-120" type="number" min="10" step="10" />
              </div>
            </div>
            <div class="srow">
              <div class="srow-txt">
                <b>{{ t.settings.general.taskScanCount.label }}</b>
                <p>{{ t.settings.general.taskScanCount.hint }}</p>
              </div>
              <div class="srow-ctl">
                <input v-model.number="settings.state.taskScanCount" class="input w-120" type="number" min="100" step="100" />
              </div>
            </div>
            <div class="srow">
              <div class="srow-txt">
                <b>{{ t.settings.general.treeNodeLimit.label }}</b>
                <p>{{ t.settings.general.treeNodeLimit.hint }}</p>
              </div>
              <div class="srow-ctl">
                <input v-model.number="settings.state.treeNodeLimit" class="input w-120" type="number" min="1000" step="1000" />
              </div>
            </div>
            <div class="srow">
              <div class="srow-txt">
                <b>{{ t.settings.general.confirmDelete.label }}</b>
                <p>{{ t.settings.general.confirmDelete.hint }}</p>
              </div>
              <div class="srow-ctl"><Sw v-model="settings.state.confirmDelete" /></div>
            </div>
            <div class="srow">
              <div class="srow-txt">
                <b>{{ t.settings.general.ttlSoon.label }}</b>
                <p>{{ t.settings.general.ttlSoon.hint }}</p>
              </div>
              <div class="srow-ctl">
                <input v-model.number="settings.state.ttlSoonThreshold" class="input w-88" type="number" min="1" />
                <span class="muted" style="font-size: var(--fs-11)">{{ t.settings.general.seconds }}</span>
              </div>
            </div>
          </div>
        </template>

        <!-- ── 外观 ── -->
        <template v-else-if="section === 'appearance'">
          <h3>{{ t.settings.sections.appearance }}</h3>
          <p class="lead">{{ t.settings.appearance.lead }}</p>
          <div class="set-group">
            <!-- 改动由设置 store 的 watcher 即时应用，不重载窗口（doc/frontend/i18n.md「语言设置」） -->
            <div class="srow">
              <div class="srow-txt">
                <b>{{ t.settings.appearance.language.label }}</b>
              </div>
              <div class="srow-ctl">
                <div class="select">
                  <select v-model="settings.state.language" class="input w-160">
                    <option v-for="option in languageChoices" :key="option.value" :value="option.value">
                      {{ option.label }}
                    </option>
                  </select>
                  <span class="caret"><Icon name="chevron-down" :size="12" /></span>
                </div>
              </div>
            </div>
            <div class="srow is-disabled">
              <div class="srow-txt">
                <b>{{ t.settings.appearance.darkTheme.label }}</b>
                <p>{{ t.settings.appearance.darkTheme.hint }}</p>
              </div>
              <div class="srow-ctl"><Sw :model-value="false" disabled /></div>
            </div>
            <div class="srow">
              <div class="srow-txt">
                <b>{{ t.settings.appearance.density.label }}</b>
                <p>{{ t.settings.appearance.density.hint }}</p>
              </div>
              <div class="srow-ctl"><Seg v-model="settings.state.density" :options="densityOptions" /></div>
            </div>
            <div class="srow">
              <div class="srow-txt">
                <b>{{ t.settings.appearance.uiFont.label }}</b>
                <p>{{ t.settings.appearance.uiFont.hint }}</p>
              </div>
              <div class="srow-ctl">
                <div class="select">
                  <select v-model="settings.state.uiFont" class="input w-160">
                    <option value="">{{ t.settings.appearance.defaultFont }}</option>
                    <option v-for="font in settings.fontCandidates" :key="font" :value="font">{{ font }}</option>
                  </select>
                  <span class="caret"><Icon name="chevron-down" :size="12" /></span>
                </div>
              </div>
            </div>
            <div class="srow">
              <div class="srow-txt">
                <b>{{ t.settings.appearance.monoFont.label }}</b>
                <p>{{ t.settings.appearance.monoFont.hint }}</p>
              </div>
              <div class="srow-ctl">
                <div class="select">
                  <select v-model="settings.state.monoFont" class="input w-160">
                    <option value="">{{ t.settings.appearance.defaultFont }}</option>
                    <option v-for="font in settings.fontCandidates" :key="font" :value="font">{{ font }}</option>
                  </select>
                  <span class="caret"><Icon name="chevron-down" :size="12" /></span>
                </div>
              </div>
            </div>
            <div class="srow">
              <div class="srow-txt">
                <b>{{ t.settings.appearance.zoom.label }}</b>
                <p>{{ t.settings.appearance.zoom.current(Math.round(settings.state.zoom * 100)) }}</p>
              </div>
              <div class="srow-ctl">
                <Btn size="sm" icon="minus" icon-only @click="settings.setZoom(settings.state.zoom - 0.1)" />
                <Btn size="sm" @click="settings.setZoom(1)">100%</Btn>
                <Btn size="sm" icon="plus" icon-only @click="settings.setZoom(settings.state.zoom + 0.1)" />
              </div>
            </div>
          </div>

          <div class="set-group">
            <div class="cap">{{ t.settings.appearance.keyTree }}</div>
            <div class="srow">
              <div class="srow-txt">
                <b>{{ t.settings.appearance.defaultView.label }}</b>
                <p>{{ t.settings.appearance.defaultView.hint }}</p>
              </div>
              <div class="srow-ctl"><Seg v-model="settings.state.defaultTreeMode" :options="treeModeOptions" /></div>
            </div>
            <div class="srow">
              <div class="srow-txt">
                <b>{{ t.settings.appearance.compactPaths.label }}</b>
                <p>{{ t.settings.appearance.compactPaths.hint }}</p>
              </div>
              <div class="srow-ctl"><Sw v-model="settings.state.compactPaths" /></div>
            </div>
            <div class="srow">
              <div class="srow-txt">
                <b>{{ t.settings.appearance.indentGuides.label }}</b>
                <p>{{ t.settings.appearance.indentGuides.hint }}</p>
              </div>
              <div class="srow-ctl"><Sw v-model="settings.state.indentGuides" /></div>
            </div>
            <div class="srow">
              <div class="srow-txt">
                <b>{{ t.settings.appearance.treeTtl.label }}</b>
                <p>{{ t.settings.appearance.treeTtl.hint }}</p>
              </div>
              <div class="srow-ctl"><Sw v-model="settings.state.treeTtl" /></div>
            </div>
          </div>
        </template>

        <!-- ── 编辑器 ── -->
        <template v-else-if="section === 'editor'">
          <h3>{{ t.settings.sections.editor }}</h3>
          <p class="lead">{{ t.settings.editor.lead }}</p>
          <div class="set-group">
            <div class="srow">
              <div class="srow-txt">
                <b>{{ t.settings.editor.wordWrap.label }}</b>
                <p>{{ t.settings.editor.wordWrap.hint }}</p>
              </div>
              <div class="srow-ctl"><Sw v-model="settings.state.editorWordWrap" /></div>
            </div>
            <div class="srow">
              <div class="srow-txt">
                <b>{{ t.settings.editor.minimap.label }}</b>
                <p>{{ t.settings.editor.minimap.hint }}</p>
              </div>
              <div class="srow-ctl"><Sw v-model="settings.state.editorMinimap" /></div>
            </div>
            <div class="srow">
              <div class="srow-txt"><b>{{ t.settings.editor.tabSize }}</b></div>
              <div class="srow-ctl">
                <input v-model.number="settings.state.editorTabSize" class="input w-64" type="number" min="1" max="8" />
              </div>
            </div>
            <div class="srow">
              <div class="srow-txt">
                <b>{{ t.settings.editor.formatJson.label }}</b>
                <p>{{ t.settings.editor.formatJson.hint }}</p>
              </div>
              <div class="srow-ctl"><Sw v-model="settings.state.formatJsonOnOpen" /></div>
            </div>
          </div>
        </template>

        <!-- ── 连接与安全 ── -->
        <template v-else-if="section === 'security'">
          <h3>{{ t.settings.sections.security }}</h3>
          <p class="lead">{{ t.settings.security.lead }}</p>
          <div class="banner banner-info" style="margin-top: 12px">
            <Icon name="lock" :size="16" />
            <span>{{ t.settings.security.keychain }}</span>
          </div>
          <div class="banner banner-warn" style="margin-top: 10px">
            <Icon name="shield" :size="16" />
            <span>{{ t.settings.security.rsaUnsupported }}</span>
          </div>

          <div class="set-group">
            <div class="cap">{{ t.settings.security.savedConnections(connections.items.length) }}</div>
            <div v-for="item in connections.items" :key="item.key" class="srow">
              <div class="srow-txt">
                <b>{{ item.name }}</b>
                <p class="mono">{{ item.host }}:{{ item.port }}</p>
              </div>
              <div class="srow-ctl">
                <span v-if="item.readonly" class="tag tag-danger">{{ t.common.readonly }}</span>
                <span v-if="item.hasAuth" class="tag tag-ok">{{ t.settings.security.passwordTag }}</span>
                <span v-if="item.tlsEnabled" class="tag">TLS</span>
                <span v-if="item.sshEnabled" class="tag">SSH</span>
                <Btn size="sm" icon="pencil" icon-only :title="t.common.edit" @click="ui.openConnectionDialog(item.key)" />
              </div>
            </div>
          </div>
        </template>

        <!-- ── 数据查看器 ── -->
        <template v-else-if="section === 'viewer'">
          <h3>{{ t.settings.sections.viewer }}</h3>
          <p class="lead">{{ t.settings.viewer.lead }}</p>
          <table class="dt" style="margin-top: 12px">
            <thead>
              <tr>
                <th style="width: 180px">{{ t.settings.viewer.columns.codec }}</th>
                <th style="width: 160px">{{ t.settings.viewer.columns.declared }}</th>
                <th style="width: 120px">{{ t.settings.viewer.columns.status }}</th>
                <!-- 「能不能跑」与「能不能自动识别」是两个维度，摆成两列才看得出来 -->
                <th>{{ t.settings.viewer.columns.detect }}</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="codec in CODECS" :key="codec.name">
                <td>{{ codec.label }}</td>
                <td class="muted">{{ CONCLUSION_LABEL[codec.conclusion] }}</td>
                <td>
                  <span v-if="isImplemented(codec.name)" class="tag tag-ok">{{ t.settings.viewer.implemented }}</span>
                  <span v-else class="tag tag-warn">{{ t.settings.viewer.notImplemented }}</span>
                </td>
                <td class="muted">{{ codec.detectable ? t.settings.viewer.detectable : t.settings.viewer.manualOnly }}</td>
              </tr>
            </tbody>
          </table>
          <!-- 声明的能力和已实现的能力是两回事，别让用户点到一个必然报错的选项 -->
          <div class="banner banner-info" style="margin-top: 12px">
            <Icon name="info" :size="16" />
            <span>{{ t.settings.viewer.note }}</span>
          </div>
        </template>

        <!-- ── 格式化器 ── -->
        <template v-else-if="section === 'formatter'">
          <h3>{{ t.settings.sections.formatter }}</h3>
          <p class="lead">{{ t.settings.formatter.lead }}</p>
          <div class="set-group">
            <div class="srow">
              <div class="srow-txt">
                <b>{{ t.settings.formatter.command.label }}</b>
                <p>{{ t.settings.formatter.command.hint }}</p>
              </div>
              <div class="srow-ctl">
                <input v-model="settings.state.formatterCommand" class="input mono w-160" placeholder="C:\tools\fmt.exe" />
              </div>
            </div>
            <div class="srow">
              <div class="srow-txt">
                <b>{{ t.settings.formatter.params.label }}</b>
                <p>{{ t.settings.formatter.params.hint }}</p>
              </div>
              <div class="srow-ctl">
                <input v-model="settings.state.formatterParams" class="input mono w-160" placeholder="--input {file}" />
              </div>
            </div>
            <div class="srow">
              <div class="srow-txt"><b>{{ t.settings.formatter.timeout }}</b></div>
              <div class="srow-ctl">
                <input v-model.number="settings.state.formatterTimeoutMs" class="input w-120" type="number" min="100" step="100" />
                <span class="muted" style="font-size: var(--fs-11)">{{ t.settings.formatter.ms }}</span>
              </div>
            </div>
            <div class="srow">
              <div class="srow-txt">
                <b>{{ t.settings.formatter.maxOutput.label }}</b>
                <p>{{ t.settings.formatter.maxOutput.hint }}</p>
              </div>
              <div class="srow-ctl">
                <input v-model.number="settings.state.formatterMaxOutputBytes" class="input w-120" type="number" min="1024" step="1024" />
                <span class="muted" style="font-size: var(--fs-11)">{{ t.settings.formatter.bytes }}</span>
              </div>
            </div>
          </div>

          <div class="banner banner-warn" style="margin-top: 12px">
            <Icon name="shield" :size="16" />
            <span><MarkedText :text="t.settings.formatter.batRejected" /></span>
          </div>

          <div class="set-group">
            <div class="cap">{{ t.settings.formatter.trial }}</div>
            <div class="field" style="grid-template-columns: 80px minmax(0, 1fr)">
              <label>{{ t.settings.formatter.sample }}</label>
              <div class="field-ctl">
                <input v-model="formatterSample" class="input mono grow" />
                <Btn
                  size="sm"
                  :disabled="!settings.state.formatterCommand || formatterBusy"
                  @click="testFormatter"
                >
                  {{ t.settings.formatter.run }}
                </Btn>
              </div>
            </div>
            <div v-if="formatterResult" class="banner" :class="formatterResult.ok ? 'banner-ok' : 'banner-danger'" style="margin-top: 8px">
              <Icon :name="formatterResult.ok ? 'circle-check' : 'alert-circle'" :size="16" />
              <div style="min-width: 0">
                <div v-if="formatterResult.preview" class="mono selectable" style="font-size: var(--fs-10); opacity: .8">
                  {{ formatterResult.preview }}
                </div>
                <pre class="mono selectable" style="margin-top: 4px; white-space: pre-wrap; word-break: break-word">{{ formatterResult.text }}</pre>
              </div>
            </div>
          </div>
        </template>

        <!-- ── 快捷键 ── -->
        <template v-else-if="section === 'shortcuts'">
          <h3>{{ t.settings.sections.shortcuts }}</h3>
          <p class="lead">{{ t.settings.shortcuts.lead }}</p>
          <table class="dt" style="margin-top: 12px">
            <thead>
              <tr>
                <th style="width: 200px">{{ t.settings.shortcuts.columns.action }}</th>
                <th>{{ t.settings.shortcuts.columns.keys }}</th>
              </tr>
            </thead>
            <tbody>
              <tr><td>{{ t.settings.shortcuts.newKeyBrowser }}</td><td><span class="kbd">Ctrl</span> <span class="kbd">B</span></td></tr>
              <tr><td>{{ t.settings.shortcuts.newCli }}</td><td><span class="kbd">Ctrl</span> <span class="kbd">`</span></td></tr>
              <tr>
                <td>{{ t.settings.shortcuts.closeTab }}</td>
                <td><span class="kbd">Ctrl</span> <span class="kbd">W</span>{{ t.settings.shortcuts.notInInputs }}</td>
              </tr>
              <tr><td>{{ t.settings.shortcuts.refresh }}</td><td><span class="kbd">F5</span></td></tr>
              <tr>
                <td>{{ t.settings.shortcuts.treeNavigation }}</td>
                <td><span class="kbd">↑</span> <span class="kbd">↓</span> <span class="kbd">←</span> <span class="kbd">→</span></td>
              </tr>
              <tr>
                <td>{{ t.settings.shortcuts.cliHistory }}</td>
                <td><span class="kbd">↑</span> <span class="kbd">↓</span>{{ t.settings.shortcuts.inCli }}</td>
              </tr>
              <tr>
                <td>{{ t.settings.shortcuts.deleteWord }}</td>
                <td><span class="kbd">Ctrl</span> <span class="kbd">W</span>{{ t.settings.shortcuts.inCli }}</td>
              </tr>
              <tr>
                <td>{{ t.settings.shortcuts.clearScreen }}</td>
                <td><span class="kbd">Ctrl</span> <span class="kbd">L</span>{{ t.settings.shortcuts.inCli }}</td>
              </tr>
            </tbody>
          </table>
        </template>

        <!-- ── 关于 ── -->
        <template v-else>
          <h3>{{ t.settings.sections.about }}</h3>
          <p class="lead">Tsubasa Redis Manager · {{ version }}</p>

          <div class="set-group">
            <div class="cap">{{ t.settings.about.project }}</div>
            <div class="srow">
              <div class="srow-txt">
                <b>{{ t.settings.about.homepage }}</b>
                <p>github.com/AoShizuku/TsubasaRedisManager</p>
              </div>
              <div class="srow-ctl">
                <Btn
                  size="sm"
                  variant="ghost"
                  icon="external-link"
                  @click="openExternal('https://github.com/AoShizuku/TsubasaRedisManager')"
                >
                  {{ t.common.open }}
                </Btn>
              </div>
            </div>
          </div>

          <div class="set-group">
            <div class="cap">{{ t.settings.about.license }}</div>
            <div class="srow">
              <div class="srow-txt">
                <b>MIT License</b>
                <p>{{ t.settings.about.mitNotice }}</p>
              </div>
            </div>
            <div class="srow">
              <div class="srow-txt">
                <b>{{ t.settings.about.thirdParty.label }}</b>
                <p>{{ t.settings.about.thirdParty.hint }}</p>
                <dl class="credits">
                  <template v-for="item in CREDITS" :key="item.name">
                    <dt>{{ item.name }}</dt>
                    <dd>{{ item.license }}</dd>
                  </template>
                </dl>
              </div>
              <div class="srow-ctl">
                <Btn size="sm" icon="file-text" @click="showLicenses">{{ t.settings.about.viewLicenses }}</Btn>
              </div>
            </div>
            <!-- CC BY 4.0 要求署名必须传达给接收者，所以它得出现在这里而不是
                 只躺在仓库的声明文件里。monaco 自己的 LICENSE 没提这件事。 -->
            <div class="srow">
              <div class="srow-txt">
                <b>{{ t.settings.about.codicon.label }}</b>
                <p>{{ t.settings.about.codicon.hint }}</p>
              </div>
              <div class="srow-ctl">
                <Btn
                  size="sm"
                  variant="ghost"
                  icon="external-link"
                  @click="openExternal('https://creativecommons.org/licenses/by/4.0/')"
                >
                  {{ t.settings.about.licenseTerms }}
                </Btn>
              </div>
            </div>
          </div>

          <div class="set-group">
            <div class="cap">{{ t.settings.update.heading }}</div>
            <div class="srow">
              <div class="srow-txt">
                <b>{{ t.settings.update.endpoint.label }}</b>
                <p>{{ t.settings.update.endpoint.hint }}</p>
              </div>
              <div class="srow-ctl">
                <input v-model="settings.state.updateEndpoint" class="input mono w-160" placeholder="https://…" />
                <Btn size="sm" :disabled="updateBusy" @click="doCheckUpdate">{{ t.settings.update.check }}</Btn>
              </div>
            </div>
            <div v-if="update" class="srow">
              <div class="srow-txt">
                <b>
                  <template v-if="update.status === 'available'">
                    {{ t.settings.update.status.available(update.latestVersion ?? '') }}
                  </template>
                  <template v-else-if="update.status === 'notAvailable'">{{ t.settings.update.status.notAvailable }}</template>
                  <template v-else-if="update.status === 'notConfigured'">{{ t.settings.update.status.notConfigured }}</template>
                  <template v-else>{{ t.settings.update.status.failed }}</template>
                </b>
                <p>
                  {{ t.settings.update.currentVersion(update.currentVersion) }}{{ update.message ? ` · ${update.message}` : '' }}
                </p>
              </div>
              <div class="srow-ctl">
                <Btn
                  v-if="update.releaseUrl"
                  size="sm"
                  icon="external-link"
                  @click="openExternal(update.releaseUrl)"
                >
                  {{ t.settings.update.view }}
                </Btn>
              </div>
            </div>
            <div class="srow">
              <div class="srow-txt">
                <b>{{ t.settings.reset.label }}</b>
                <p>{{ t.settings.reset.hint }}</p>
              </div>
              <div class="srow-ctl"><Btn size="sm" variant="danger" @click="resetAll">{{ t.settings.reset.button }}</Btn></div>
            </div>
          </div>
        </template>
      </div>
    </div>
  </Dlg>
</template>
