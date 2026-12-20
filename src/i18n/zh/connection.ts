/** 连接对话框：新建 / 编辑连接、测试连接、表单校验。 */
export default {
  titleNew: '新建连接',
  titleEdit: '编辑连接',
  keychainNote: '密码与私钥口令保存在系统密钥链，不写进配置文件',
  /** 对话框顶部的分页，按 `ValidationIssue.tab` 取。 */
  tab: {
    general: '常规',
    tls: 'TLS',
    ssh: 'SSH',
    sentinel: '哨兵',
    advanced: '高级',
  },
  /** 分页上的小标签：该页的功能已启用。 */
  tabOn: '开',

  name: '名称',
  namePlaceholder: '留空则用 主机:端口/db',
  host: '主机',
  username: '用户名',
  usernamePlaceholder: 'Redis 6 之前留空',
  password: '密码',
  /** 秘密字段已存进密钥链时的占位文字。 */
  savedSecretPlaceholder: '已保存，留空则保持不变',
  keychain: '密钥链',
  keychainTitle: '保存在系统密钥链',
  clearAuth: '从密钥链中删除已保存的密码',
  db: '数据库',
  color: '标记颜色',
  noColor: '不标记',
  readonly: '只读模式',
  readonlyHint: '拦截所有写命令。生产库建议开启。',

  tls: {
    enable: '启用 TLS',
    ca: 'CA 证书',
    caPlaceholder: 'ca.crt 的路径',
    cert: '客户端证书',
    certPlaceholder: 'client.crt 的路径',
    key: '客户端私钥',
    keyPlaceholder: 'client.key 的路径',
    servername: 'SNI 主机名',
    servernamePlaceholder: '证书里的主机名与连接地址不同时填写',
    insecure: '跳过证书校验',
    insecureWarning: '关闭证书校验后，连接可被中间人劫持。只在自签测试环境里用。',
  },

  ssh: {
    enable: '启用 SSH 隧道',
    host: 'SSH 主机',
    privateKey: '私钥',
    passphrase: '私钥口令',
    timeout: '超时',
    seconds: '秒',
    rsaUnsupported:
      'RSA 私钥暂不可用：所依赖的 Rust 加密库对 RUSTSEC-2023-0071 尚无修复版本。请改用 Ed25519 或 ECDSA 私钥。',
  },

  sentinel: {
    enable: '启用哨兵',
    clusterOn: '已启用集群模式',
    nodePassword: '节点密码',
    nodePasswordPlaceholder: '数据节点与哨兵密码不同时填写',
    hint: '上面「常规」里填的主机与密码用于连接哨兵本身，这里填的是它管理的数据节点。',
  },

  advanced: {
    cluster: '集群模式',
    sentinelOn: '已启用哨兵',
    separator: '命名空间分隔符',
    separatorHint: '决定 Key 树怎么折叠层级；留空则不折叠',
    conflict: '集群与哨兵不能同时启用 —— 后端在建立连接计划时会直接拒绝这种组合。',
  },

  test: '测试连接',
  testOk: (name: string) => `连接成功：${name}`,
  testFailed: '连接测试失败',
  loadFailed: '读取连接配置失败',
  savedReconnect: '配置已更新，该连接已断开，请重新连接',
  savedUnsavedSecrets: '连接配置已保存，但系统密钥链不可用，密码不会被保存；连接时可右键选择「使用临时凭据连接…」',
  savedUnsavedSecretsReconnect:
    '连接配置已保存，但系统密钥链不可用，密码不会被保存；该连接已断开，请重新连接（需要密码时可右键选择「使用临时凭据连接…」）',
  updated: '连接已更新',
  saved: '连接已保存',

  /** 临时凭据对话框（密钥链不可用、凭据缺失，或手动「使用临时凭据连接」）。 */
  transient: {
    title: '输入临时凭据',
    note: '仅本次使用，保存在内存中而不写入磁盘；重启应用，或编辑、删除该连接后清除。留空的字段保持不变，密钥链可用时仍从密钥链读取。',
    missing: '缺失',
    connect: '连接',
    fields: {
      redisAuth: '连接密码',
      sshPassword: 'SSH 密码',
      sshPassphrase: 'SSH 私钥口令',
      sentinelNodePassword: '哨兵节点密码',
    },
  },

  /** 前端即时校验（`connectionDraft.ts` 的 `validate`）。后端那道校验才是权威。 */
  issue: {
    hostRequired: '必须填写 Redis 主机地址',
    clusterWithSentinel: '集群与哨兵不能同时启用',
    masterNameRequired: '必须填写哨兵的 master name',
    sshHostAndUser: 'SSH 必须填写主机与用户名',
    sshSecret: 'SSH 必须提供密码或私钥',
  },
} as const
