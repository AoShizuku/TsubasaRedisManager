import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { useUiStore } from './ui'

/*
 * 确认框与值编辑框都只有一个槽位。前一个没答就来了新的：前一个必须按「取消」了结，
 * 否则它的 Promise 永远挂着，调用方的 busy 标志（如消费组页的 acking）就此卡死。
 */
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

describe('ui 的单槽对话框', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
  })

  it('新的确认框顶掉前一个时，前一个按取消了结，新的照常等用户回答', async () => {
    const ui = useUiStore()
    const first = ui.confirm({ title: '一', body: '第一个' })
    const second = ui.confirm({ title: '二', body: '第二个' })

    await expect(first).resolves.toBe(false)
    expect(ui.confirmState?.title).toBe('二')
    expect(ui.confirmState?.open).toBe(true)

    ui.resolveConfirm(true)
    await expect(second).resolves.toBe(true)
    expect(ui.confirmState?.open).toBe(false)
  })

  it('答过的确认框不会被下一个再了结一次', async () => {
    const ui = useUiStore()
    const first = ui.confirm({ title: '一', body: '第一个' })
    ui.resolveConfirm(true)
    await expect(first).resolves.toBe(true)

    const second = ui.confirm({ title: '二', body: '第二个' })
    ui.resolveConfirm(false)
    await expect(second).resolves.toBe(false)
  })

  it('值编辑框同样：被顶掉的按取消（null）了结', async () => {
    const ui = useUiStore()
    const first = ui.prompt({ title: '一', fields: [{ name: 'v', label: '值' }] })
    const second = ui.prompt({ title: '二', fields: [{ name: 'v', label: '值', value: 'x' }] })

    await expect(first).resolves.toBeNull()
    expect(ui.promptState?.title).toBe('二')

    ui.resolvePrompt({ v: 'y' })
    await expect(second).resolves.toEqual({ v: 'y' })
  })

  it('临时凭据框：提交后直接返还并清空状态，取消返还 null，被顶掉的按取消了结', async () => {
    const ui = useUiStore()
    const first = ui.promptSecrets({
      connectionName: 'prod',
      reason: '系统密钥链不可用',
      fields: ['redisAuth', 'sshPassword'],
      missingField: 'sshPassword',
    })
    expect(ui.secretPromptState?.connectionName).toBe('prod')
    expect(ui.secretPromptState?.missingField).toBe('sshPassword')

    // 新的临时凭据框顶掉前一个时，前一个按 null 了结，不挂死调用方
    const second = ui.promptSecrets({
      connectionName: 'staging',
      fields: ['redisAuth'],
    })
    await expect(first).resolves.toBeNull()
    expect(ui.secretPromptState?.connectionName).toBe('staging')
    expect(ui.secretPromptState?.missingField).toBeNull()

    ui.resolveSecretPrompt({ redisAuth: 'once-only' })
    await expect(second).resolves.toEqual({ redisAuth: 'once-only' })
    expect(ui.secretPromptState).toBeNull()

    // 取消返还 null 且状态清空
    const third = ui.promptSecrets({ connectionName: 'dev', fields: ['redisAuth'] })
    ui.resolveSecretPrompt(null)
    await expect(third).resolves.toBeNull()
    expect(ui.secretPromptState).toBeNull()
  })
})
