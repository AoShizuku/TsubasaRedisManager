<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import Btn from '@/components/ui/Btn.vue'
import Cbx from '@/components/ui/Cbx.vue'
import Dlg from '@/components/ui/Dlg.vue'
import Icon from '@/components/ui/Icon.vue'
import Sw from '@/components/ui/Sw.vue'
import {
  CONNECTION_COLORS,
  draftFromForm,
  emptyForm,
  formFromDraft,
  validate,
  type ConnectionForm,
} from './connectionDraft'
import { getConnection } from '@/api/connections'
import { openConnection as openRawConnection, closeConnection } from '@/api/redis'
import { useConnectionsStore } from '@/stores/connections'
import { useSessionsStore } from '@/stores/sessions'
import { useTabsStore } from '@/stores/tabs'
import { useUiStore } from '@/stores/ui'
import { t } from '@/i18n'

const connections = useConnectionsStore()
const sessions = useSessionsStore()
const tabs = useTabsStore()
const ui = useUiStore()

type TabKey = 'general' | 'tls' | 'ssh' | 'sentinel' | 'advanced'

/** 分页名在渲染时按 key 取（`t.connection.tab`）。 */
const TABS: readonly TabKey[] = ['general', 'tls', 'ssh', 'sentinel', 'advanced']

const tab = ref<TabKey>('general')
const form = ref<ConnectionForm>(emptyForm())
const saving = ref(false)
const testing = ref(false)
const testResult = ref<{ ok: boolean; text: string } | null>(null)

const open = computed({
  get: () => ui.connectionDialog.open,
  set: (value: boolean) => {
    if (!value) ui.closeConnectionDialog()
  },
})

const isEdit = computed(() => !!form.value.key)
const issues = computed(() => validate(form.value))
const issuesFor = (key: TabKey) => issues.value.filter((issue) => issue.tab === key)

watch(
  () => ui.connectionDialog,
  async (state) => {
    if (!state.open) return
    tab.value = 'general'
    testResult.value = null
    if (!state.key) {
      form.value = emptyForm()
      return
    }
    try {
      form.value = formFromDraft(await getConnection(state.key))
    } catch (error) {
      ui.notifyError(error, t.connection.loadFailed)
      ui.closeConnectionDialog()
    }
  },
  { deep: true },
)

/**
 * 测试连接：真的开一次再立刻关掉。
 * 编辑已存连接时如果密码留空（表示"沿用密钥链里的"），这里拿不到它，
 * 所以测的是"当前表单里填的东西"，会如实说明。
 */
async function test() {
  if (issues.value.length) {
    tab.value = issues.value[0].tab
    return
  }
  testing.value = true
  testResult.value = null
  try {
    const draft = draftFromForm(form.value)
    const opened = await openRawConnection({
      host: draft.host,
      port: draft.port,
      auth: draft.auth,
      username: draft.username,
      db: draft.db,
      name: draft.name,
      separator: draft.separator,
      connectionReadOnly: draft.connectionReadOnly,
      cluster: draft.cluster,
      sslOptions: draft.sslOptions,
      sshOptions: draft.sshOptions
        ? {
            host: draft.sshOptions.host,
            port: draft.sshOptions.port,
            username: draft.sshOptions.username,
            password: draft.sshOptions.password,
            privatekey: draft.sshOptions.privatekey,
            passphrase: draft.sshOptions.passphrase,
            timeout: draft.sshOptions.timeout,
          }
        : null,
      sentinelOptions: draft.sentinelOptions
        ? {
            masterName: draft.sentinelOptions.masterName,
            nodePassword: draft.sentinelOptions.nodePassword,
          }
        : null,
    })
    await closeConnection(opened.connectionId)
    testResult.value = { ok: true, text: t.connection.testOk(opened.connectionName) }
  } catch (error) {
    const fault = ui.notifyError(error, t.connection.testFailed)
    testResult.value = { ok: false, text: fault.text }
  } finally {
    testing.value = false
  }
}

async function save() {
  if (issues.value.length) {
    tab.value = issues.value[0].tab
    return
  }
  saving.value = true
  try {
    const result = await connections.save(draftFromForm(form.value))
    const saved = result.summary
    sessions.invalidateDraft(saved.key)

    /*
     * 已经开着的会话必须一起作废。会话在 redis_open_connection 那一刻就把
     * 只读、db、凭据全部定死了，改配置不会追溯到它身上 —— 不断开的话，
     * 把连接改成只读后，那个旧会话的 writable_runtime 仍然放行写命令。
     * 侧栏折叠连接并不断开会话，所以"看起来没连着"也可能有活的会话。
     * 删除连接那条路径同理，它也是先 disconnect 再删。
     */
    const affected = sessions.sessionIdsFor(saved.key)
    for (const id of affected) tabs.closeBySession(id)
    await sessions.closeConnection(saved.key)

    if (result.unsavedSecrets.length > 0) {
      ui.notify(
        'warn',
        affected.length ? t.connection.savedUnsavedSecretsReconnect : t.connection.savedUnsavedSecrets,
      )
    } else if (affected.length) {
      ui.notify('warn', t.connection.savedReconnect)
    } else {
      ui.notify('ok', isEdit.value ? t.connection.updated : t.connection.saved)
    }
    ui.closeConnectionDialog()
  } catch (error) {
    ui.notifyError(error, t.common.saveFailed)
  } finally {
    saving.value = false
  }
}
</script>

<template>
  <Dlg
    v-model:open="open"
    :title="isEdit ? t.connection.titleEdit : t.connection.titleNew"
    :description="isEdit ? form.name || form.host : t.connection.keychainNote"
    :width="620"
    :busy="saving"
  >
    <template #tabs>
      <div class="dlg-tabs">
        <button
          v-for="item in TABS"
          :key="item"
          class="dlg-tab"
          :class="{ 'is-active': tab === item }"
          @click="tab = item"
        >
          {{ t.connection.tab[item] }}
          <span v-if="issuesFor(item).length" class="tag tag-danger">!</span>
          <span v-else-if="item === 'tls' && form.tlsEnabled" class="tag tag-ok">{{ t.connection.tabOn }}</span>
          <span v-else-if="item === 'ssh' && form.sshEnabled" class="tag tag-ok">{{ t.connection.tabOn }}</span>
          <span v-else-if="item === 'sentinel' && form.sentinelEnabled" class="tag tag-ok">{{ t.connection.tabOn }}</span>
        </button>
      </div>
    </template>

    <!-- ── 常规 ── -->
    <div v-if="tab === 'general'" class="form">
      <div class="field">
        <label>{{ t.connection.name }}</label>
        <div class="field-ctl">
          <input v-model="form.name" class="input" :placeholder="t.connection.namePlaceholder" />
        </div>
      </div>
      <div class="field">
        <label>{{ t.connection.host }}</label>
        <div class="field-ctl">
          <input v-model="form.host" class="input mono grow" placeholder="127.0.0.1" />
          <input v-model.number="form.port" class="input mono w-88" type="number" min="1" max="65535" />
        </div>
      </div>
      <div class="field">
        <label>{{ t.connection.username }}</label>
        <div class="field-ctl">
          <input v-model="form.username" class="input" :placeholder="t.connection.usernamePlaceholder" />
        </div>
      </div>
      <div class="field">
        <label>{{ t.connection.password }}</label>
        <div class="field-ctl">
          <input
            v-model="form.auth"
            class="input grow"
            type="password"
            :placeholder="form.hasAuth ? t.connection.savedSecretPlaceholder : ''"
            :disabled="form.clearAuth"
          />
          <span v-if="form.hasAuth" class="tag tag-ok" :title="t.connection.keychainTitle">
            <Icon name="lock" :size="12" />
            {{ t.connection.keychain }}
          </span>
        </div>
      </div>
      <div v-if="form.hasAuth" class="field">
        <label />
        <div class="field-ctl">
          <Cbx v-model="form.clearAuth" />
          <span style="font-size: var(--fs-12)">{{ t.connection.clearAuth }}</span>
        </div>
      </div>
      <div class="field">
        <label>{{ t.connection.db }}</label>
        <div class="field-ctl">
          <input v-model.number="form.db" class="input w-88" type="number" min="0" :disabled="form.cluster" />
          <span v-if="form.cluster" class="muted" style="font-size: var(--fs-11)">{{ t.common.clusterDbOnly }}</span>
        </div>
      </div>
      <div class="field">
        <label>{{ t.connection.color }}</label>
        <div class="field-ctl swatches">
          <button
            v-for="color in CONNECTION_COLORS"
            :key="color || 'none'"
            class="swatch"
            :class="{ 'is-on': form.color === color }"
            :style="{ background: color || 'var(--bg-inset)' }"
            :title="color || t.connection.noColor"
            @click="form.color = color"
          />
        </div>
      </div>
      <div class="field">
        <label>{{ t.connection.readonly }}</label>
        <div class="field-ctl">
          <Sw v-model="form.readonly" />
          <span class="muted" style="font-size: var(--fs-11)">
            {{ t.connection.readonlyHint }}
          </span>
        </div>
      </div>
    </div>

    <!-- ── TLS ── -->
    <div v-else-if="tab === 'tls'" class="form">
      <div class="field">
        <label>{{ t.connection.tls.enable }}</label>
        <div class="field-ctl"><Sw v-model="form.tlsEnabled" /></div>
      </div>
      <template v-if="form.tlsEnabled">
        <div class="field">
          <label>{{ t.connection.tls.ca }}</label>
          <div class="field-ctl">
            <input v-model="form.tls.ca" class="input mono" :placeholder="t.connection.tls.caPlaceholder" />
          </div>
        </div>
        <div class="field">
          <label>{{ t.connection.tls.cert }}</label>
          <div class="field-ctl">
            <input v-model="form.tls.cert" class="input mono" :placeholder="t.connection.tls.certPlaceholder" />
          </div>
        </div>
        <div class="field">
          <label>{{ t.connection.tls.key }}</label>
          <div class="field-ctl">
            <input v-model="form.tls.key" class="input mono" :placeholder="t.connection.tls.keyPlaceholder" />
          </div>
        </div>
        <div class="field">
          <label>{{ t.connection.tls.servername }}</label>
          <div class="field-ctl">
            <input v-model="form.tls.servername" class="input mono" :placeholder="t.connection.tls.servernamePlaceholder" />
          </div>
        </div>
        <div class="field">
          <label>{{ t.connection.tls.insecure }}</label>
          <div class="field-ctl">
            <Sw v-model="form.tls.insecure as boolean" />
          </div>
        </div>
        <div v-if="form.tls.insecure" class="banner banner-danger" style="margin-top: 10px">
          <Icon name="alert-triangle" :size="16" />
          <span>{{ t.connection.tls.insecureWarning }}</span>
        </div>
      </template>
    </div>

    <!-- ── SSH ── -->
    <div v-else-if="tab === 'ssh'" class="form">
      <div class="field">
        <label>{{ t.connection.ssh.enable }}</label>
        <div class="field-ctl"><Sw v-model="form.sshEnabled" /></div>
      </div>
      <template v-if="form.sshEnabled">
        <div class="field">
          <label>{{ t.connection.ssh.host }}</label>
          <div class="field-ctl">
            <input v-model="form.ssh.host" class="input mono grow" placeholder="bastion.example.com" />
            <input v-model.number="form.ssh.port" class="input mono w-88" type="number" min="1" max="65535" />
          </div>
        </div>
        <div class="field">
          <label>{{ t.connection.username }}</label>
          <div class="field-ctl"><input v-model="form.ssh.username" class="input" /></div>
        </div>
        <div class="field">
          <label>{{ t.connection.password }}</label>
          <div class="field-ctl">
            <input
              v-model="form.ssh.password"
              class="input grow"
              type="password"
              :placeholder="form.hasSshPassword ? t.connection.savedSecretPlaceholder : ''"
            />
            <span v-if="form.hasSshPassword" class="tag tag-ok">
              <Icon name="lock" :size="12" />
              {{ t.connection.keychain }}
            </span>
          </div>
        </div>
        <div class="field">
          <label>{{ t.connection.ssh.privateKey }}</label>
          <div class="field-ctl">
            <input v-model="form.ssh.privatekey" class="input mono" placeholder="~/.ssh/id_ed25519" />
          </div>
        </div>
        <div class="field">
          <label>{{ t.connection.ssh.passphrase }}</label>
          <div class="field-ctl">
            <input
              v-model="form.ssh.passphrase"
              class="input grow"
              type="password"
              :placeholder="form.hasSshPassphrase ? t.connection.savedSecretPlaceholder : ''"
            />
            <span v-if="form.hasSshPassphrase" class="tag tag-ok">
              <Icon name="lock" :size="12" />
              {{ t.connection.keychain }}
            </span>
          </div>
        </div>
        <div class="field">
          <label>{{ t.connection.ssh.timeout }}</label>
          <div class="field-ctl">
            <input v-model.number="form.ssh.timeout" class="input w-88" type="number" min="1" />
            <span class="muted" style="font-size: var(--fs-11)">{{ t.connection.ssh.seconds }}</span>
          </div>
        </div>

        <!-- 这条限制来自依赖而不是产品选择，必须写清楚出处 -->
        <div class="banner banner-warn" style="margin-top: 12px">
          <Icon name="shield" :size="16" />
          <span>{{ t.connection.ssh.rsaUnsupported }}</span>
        </div>
      </template>
    </div>

    <!-- ── 哨兵 ── -->
    <div v-else-if="tab === 'sentinel'" class="form">
      <div class="field">
        <label>{{ t.connection.sentinel.enable }}</label>
        <div class="field-ctl">
          <Sw v-model="form.sentinelEnabled" :disabled="form.cluster" />
          <span v-if="form.cluster" class="muted" style="font-size: var(--fs-11)">
            {{ t.connection.sentinel.clusterOn }}
          </span>
        </div>
      </div>
      <template v-if="form.sentinelEnabled">
        <div class="field">
          <label>Master name</label>
          <div class="field-ctl">
            <input v-model="form.sentinel.masterName" class="input mono" placeholder="mymaster" />
          </div>
        </div>
        <div class="field">
          <label>{{ t.connection.sentinel.nodePassword }}</label>
          <div class="field-ctl">
            <input
              v-model="form.sentinel.nodePassword"
              class="input grow"
              type="password"
              :placeholder="form.hasSentinelNodePassword ? t.connection.savedSecretPlaceholder : t.connection.sentinel.nodePasswordPlaceholder"
            />
            <span v-if="form.hasSentinelNodePassword" class="tag tag-ok">
              <Icon name="lock" :size="12" />
              {{ t.connection.keychain }}
            </span>
          </div>
        </div>
        <div class="field-hint">
          {{ t.connection.sentinel.hint }}
        </div>
      </template>
    </div>

    <!-- ── 高级 ── -->
    <div v-else class="form">
      <div class="field">
        <label>{{ t.connection.advanced.cluster }}</label>
        <div class="field-ctl">
          <Sw v-model="form.cluster" :disabled="form.sentinelEnabled" />
          <span v-if="form.sentinelEnabled" class="muted" style="font-size: var(--fs-11)">
            {{ t.connection.advanced.sentinelOn }}
          </span>
        </div>
      </div>
      <div class="field">
        <label>{{ t.connection.advanced.separator }}</label>
        <div class="field-ctl">
          <input v-model="form.separator" class="input mono w-88" maxlength="4" />
          <span class="muted" style="font-size: var(--fs-11)">
            {{ t.connection.advanced.separatorHint }}
          </span>
        </div>
      </div>

      <div v-if="form.cluster && form.sentinelEnabled" class="banner banner-danger" style="margin-top: 12px">
        <Icon name="alert-triangle" :size="16" />
        <span>{{ t.connection.advanced.conflict }}</span>
      </div>
    </div>

    <template #footer>
      <Btn :disabled="testing || saving" @click="test">
        <Icon v-if="testing" name="loader" :size="16" />
        {{ t.connection.test }}
      </Btn>
      <span
        v-if="testResult"
        :style="{ fontSize: 'var(--fs-11)', color: testResult.ok ? 'var(--ok)' : 'var(--brand)' }"
        class="clip"
      >
        {{ testResult.text }}
      </span>
      <span class="spacer" />
      <span v-if="issues.length" class="muted" style="font-size: var(--fs-11); color: var(--brand)">
        {{ issues[0].message }}
      </span>
      <Btn @click="open = false">{{ t.common.cancel }}</Btn>
      <Btn variant="primary" :disabled="saving || issues.length > 0" @click="save">{{ t.common.save }}</Btn>
    </template>
  </Dlg>
</template>
