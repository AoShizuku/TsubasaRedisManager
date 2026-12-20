import { afterEach, describe, expect, it } from 'vitest'
import { setLocale } from '@/i18n'
import type { AppErrorPayload } from '@/types/ipc'
import { AppFault, toFault } from './invoke'

function payload(partial: Partial<AppErrorPayload> & Pick<AppErrorPayload, 'code'>): AppErrorPayload {
  return { message: 'English fallback', args: {}, detail: null, cause: null, recoverable: true, ...partial }
}

describe('AppFault 按 code 与 args 出句子', () => {
  afterEach(() => setLocale('zh-CN'))

  it('后端原来给英文的 code，中文界面现在是中文', () => {
    const fault = new AppFault(payload({ code: 'redis.connection_failed', detail: 'Connection refused (os error 10061)' }))
    expect(fault.message).toBe('连接失败')
    // detail 是外部原文，不翻译，接在句子后面
    expect(fault.text).toBe('连接失败：Connection refused (os error 10061)')
  })

  it('args 填进句子', () => {
    const fault = new AppFault(payload({ code: 'redis.permission_denied', args: { command: 'EXPIRE' }, detail: 'NOPERM …' }))
    expect(fault.message).toBe('当前用户无权执行 `EXPIRE`')
    const unnamed = new AppFault(payload({ code: 'redis.permission_denied' }))
    expect(unnamed.message).toBe('当前用户无权执行脚本里调用的命令')
    expect(new AppFault(payload({ code: 'redis.stream_delete_partial', args: { deleted: 1000 } })).message).toBe(
      '删除中途失败：已确认删除 1,000 条，其余请重新加载后再删（重复删除是安全的）',
    )
  })

  it('认不出的 code 显示 payload 里的原文，原型上的名字也不算 code', () => {
    expect(new AppFault(payload({ code: 'frontend.unexpected', message: 'boom' })).message).toBe('boom')
    expect(new AppFault(payload({ code: 'toString', message: 'not a code' })).message).toBe('not a code')
    // 前端自己造的错误没有 args 与 cause
    const local = toFault(new Error('local failure'))
    expect(local.code).toBe('frontend.unexpected')
    expect(local.text).toBe('local failure')
    expect(local.args).toEqual({})
  })

  it('没有原文时，cause 渲染成 detail', () => {
    const fault = new AppFault(
      payload({
        code: 'redis.stream_ack_partial',
        args: { acked: 3 },
        cause: payload({ code: 'redis.command_failed', detail: 'timed out' }),
      }),
    )
    expect(fault.detail).toBe('Redis 命令执行失败：timed out')
    expect(fault.text).toBe(
      '确认中途失败：已确认 3 条，其余请重新加载后再确认（重复确认是安全的）：Redis 命令执行失败：timed out',
    )
  })

  it('CLI 拦截：规则与上限进句子', () => {
    const select = new AppFault(
      payload({ code: 'redis.cli_command_rejected', args: { command: 'SELECT', rule: 'dbSwitch' } }),
    )
    expect(select.text).toBe(
      '`SELECT` 会让整个会话换库，已打开的标签页会跟着读写别的库，已拦下。切库请在侧栏展开对应 DB',
    )
    const blocking = new AppFault(
      payload({ code: 'redis.cli_command_rejected', args: { command: 'BLPOP', rule: 'unboundedBlock', limitSecs: 300 } }),
    )
    expect(blocking.message).toBe('`BLPOP` 的阻塞超时为 0（无限等待）或超过 300 秒，已拦下。请给一个不超过 300 秒的超时')
  })

  it('找不到格式化命令：按查找方式与平台各出一句，非 Windows 说明图形应用的 PATH 与终端不同', () => {
    const notFound = (lookup: 'file' | 'path', platform: 'windows' | 'macos' | 'linux', detail: string) =>
      new AppFault(payload({ code: 'formatter.executable_not_found', args: { lookup, platform }, detail }))

    expect(notFound('path', 'windows', 'jq').text).toBe('在 PATH 里找不到格式化命令：jq')
    // 填的是路径：不查 PATH，各平台同一句
    expect(notFound('file', 'macos', '/opt/fmt/jq').text).toBe('找不到格式化命令的可执行文件：/opt/fmt/jq')
    for (const platform of ['macos', 'linux'] as const) {
      const text = notFound('path', platform, 'jq').text
      expect(text.startsWith('图形应用的 PATH 与终端里的不同'), text).toBe(true)
      expect(text).toContain('请改填可执行文件的绝对路径')
      expect(text.endsWith('在 PATH 里找不到格式化命令：jq'), text).toBe(true)
    }
    expect(notFound('path', 'macos', 'jq').text).toContain('/opt/homebrew/bin')
    expect(notFound('path', 'linux', 'jq').text).toContain('~/.local/bin')

    setLocale('en')
    expect(notFound('path', 'windows', 'jq').text).toBe("The formatter command couldn't be found on PATH: jq")
    for (const platform of ['macos', 'linux'] as const) {
      const text = notFound('path', platform, 'jq').text
      expect(text.startsWith("Graphical apps don't get your terminal's PATH"), text).toBe(true)
      expect(text.endsWith("The formatter command couldn't be found on PATH: jq"), text).toBe(true)
    }
  })

  it('能力不足：入口守卫拦下时说出理由，运行时降级时说本次没有执行', () => {
    const blocked = new AppFault(
      payload({
        code: 'redis.capability_unsupported',
        args: { capability: 'xnack', kind: 'commandMissing', command: 'XNACK' },
      }),
    )
    expect(blocked.message).toBe('`XNACK` 不存在或已被改名，释放待确认消息（XNACK）不可用')
    const degraded = new AppFault(
      payload({ code: 'redis.capability_unsupported', args: { capability: 'setKeepTtl' }, detail: 'ERR syntax error' }),
    )
    expect(degraded.text).toBe('保存时保留过期时间（KEEPTTL）不被服务端支持，本次操作没有执行：ERR syntax error')
  })

  it('系统密钥链里找不到已保存的凭据：按字段在中英文下各出一整句', () => {
    const missing = (field: string) =>
      new AppFault(payload({ code: 'connection_store.secret_missing', args: { field } })).message

    expect(missing('redisAuth')).toBe('已保存的连接密码在系统密钥链里找不到了，请编辑连接配置重新填写')
    expect(missing('sshPassword')).toBe('已保存的 SSH 密码在系统密钥链里找不到了，请编辑连接配置重新填写')
    expect(missing('sshPassphrase')).toBe('已保存的 SSH 私钥口令在系统密钥链里找不到了，请编辑连接配置重新填写')
    expect(missing('sentinelNodePassword')).toBe('已保存的哨兵节点密码在系统密钥链里找不到了，请编辑连接配置重新填写')

    setLocale('en')
    expect(missing('redisAuth')).toBe(
      "The saved connection password wasn't found in the system keychain; edit the connection settings to enter it again",
    )
    expect(missing('sshPassword')).toBe(
      "The saved SSH password wasn't found in the system keychain; edit the connection settings to enter it again",
    )
    expect(missing('sshPassphrase')).toBe(
      "The saved SSH private key passphrase wasn't found in the system keychain; edit the connection settings to enter it again",
    )
    expect(missing('sentinelNodePassword')).toBe(
      "The saved Sentinel node password wasn't found in the system keychain; edit the connection settings to enter it again",
    )
  })

  it('系统密钥链不可用：按密钥链实现在中英文下各出一整句，Linux 指明 gnome-keyring 与 KWallet', () => {
    const unavailable = (backend: 'windows' | 'macos' | 'secret-service') =>
      new AppFault(payload({ code: 'connection_store.secret_unavailable', args: { backend } })).message

    expect(unavailable('windows')).toBe('Windows 凭据管理器不可用，无法读写连接密码')
    expect(unavailable('macos')).toBe('macOS 钥匙串不可用，无法读写连接密码')
    expect(unavailable('secret-service')).toBe(
      '系统密钥服务不可用（需要运行 gnome-keyring 或 KWallet），无法读写连接密码',
    )
    expect(unavailable('secret-service')).toContain('gnome-keyring')
    expect(unavailable('secret-service')).toContain('KWallet')

    setLocale('en')
    expect(unavailable('windows')).toBe('Windows Credential Manager is unavailable')
    expect(unavailable('macos')).toBe('macOS Keychain is unavailable')
    expect(unavailable('secret-service')).toBe(
      'The system Secret Service is unavailable (requires gnome-keyring or KWallet)',
    )
    expect(unavailable('secret-service')).toContain('gnome-keyring')
    expect(unavailable('secret-service')).toContain('KWallet')
  })

  it('英文界面出英文句子；已经产生的错误不随切换改变', () => {
    const before = new AppFault(payload({ code: 'redis.connection_not_found', detail: 'conn-1' }))
    setLocale('en')
    const after = new AppFault(payload({ code: 'redis.connection_not_found', detail: 'conn-1' }))
    expect(after.text).toBe('The connection is closed: conn-1')
    expect(before.text).toBe('连接已关闭：conn-1')
    expect(
      new AppFault(payload({ code: 'ssh.connect_timeout', args: { host: 'bastion', port: 22, seconds: 1 } })).message,
    ).toBe('Timed out connecting to SSH server bastion:22 after 1 second')
    expect(
      new AppFault(
        payload({ code: 'redis.cli_command_rejected', args: { command: 'WAIT', rule: 'sessionWait', limitSecs: 60 } }),
      ).message,
    ).toBe(
      "`WAIT` was blocked: it waits on the session's own connection, so everything else queues behind it. The timeout must be between 1 millisecond and 60 seconds",
    )
  })
})
