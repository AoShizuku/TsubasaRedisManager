import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import * as api from '@/api/connections'
import type { ConnectionSaveDraft, ConnectionSaveResult, ConnectionSummary } from '@/types/ipc'
import { useConnectionsStore } from './connections'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

vi.mock('@/api/connections', () => ({
  listConnections: vi.fn(),
  saveConnection: vi.fn(),
  deleteConnection: vi.fn(),
  reorderConnections: vi.fn(),
  migrateLegacyConnections: vi.fn(),
}))

vi.stubGlobal('localStorage', { getItem: () => null, setItem: () => {} })

const summary: ConnectionSummary = {
  key: 'conn-1',
  name: 'local',
  host: '127.0.0.1',
  port: 6379,
  username: null,
  sshHost: null,
  sshPort: null,
  sshUsername: null,
  sentinelMasterName: null,
  order: 0,
  color: null,
  cluster: false,
  readonly: false,
  sshEnabled: false,
  tlsEnabled: false,
  sentinelEnabled: false,
  hasAuth: false,
  hasSshPassword: false,
  hasSshPassphrase: false,
  hasSentinelNodePassword: false,
  hasTlsKey: false,
  hasTlsCert: false,
  hasTlsCa: false,
}

const draft: ConnectionSaveDraft = {
  name: 'local',
  host: '127.0.0.1',
  port: 6379,
  auth: 'secret',
}

describe('connections store 的保存降级返回', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    vi.resetAllMocks()
  })

  it('save 返回 { summary, unsavedSecrets } 并刷新列表', async () => {
    const degraded: ConnectionSaveResult = {
      summary,
      unsavedSecrets: ['redisAuth'],
    }
    vi.mocked(api.saveConnection).mockResolvedValueOnce(degraded)
    vi.mocked(api.listConnections).mockResolvedValueOnce([summary])

    const store = useConnectionsStore()
    const result = await store.save(draft)

    expect(api.saveConnection).toHaveBeenCalledWith(draft)
    expect(api.listConnections).toHaveBeenCalledTimes(1)
    expect(result).toEqual(degraded)
    expect(store.items).toEqual([summary])
  })

  it('正常保存时 unsavedSecrets 为空数组', async () => {
    const saved: ConnectionSaveResult = {
      summary: { ...summary, hasAuth: true },
      unsavedSecrets: [],
    }
    vi.mocked(api.saveConnection).mockResolvedValueOnce(saved)
    vi.mocked(api.listConnections).mockResolvedValueOnce([saved.summary])

    const store = useConnectionsStore()
    const result = await store.save(draft)

    expect(result).toEqual(saved)
    expect(store.items).toEqual([saved.summary])
  })
})
