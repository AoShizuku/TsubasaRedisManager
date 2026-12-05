import { count } from '../helpers'

/**
 * 设置对话框（`SettingsDialog`）。按分组嵌套，每一行设置是 `{ label, hint }`。
 * 检查更新的结果说明（`UpdateCheckResult.message`）在 `update`，这里只有状态的标题。
 */
export default {
  title: '设置',
  /** 左侧导航，也是各分组的标题。 */
  sections: {
    general: '通用',
    appearance: '外观',
    editor: '编辑器',
    security: '连接与安全',
    viewer: '数据查看器',
    formatter: '格式化器',
    shortcuts: '快捷键',
    about: '关于',
  },

  general: {
    lead: '扫描行为与删除确认。',
    /** 标签是 `SCAN COUNT` 本身，不翻译。 */
    scanCountHint: '每批扫描的提示值。调大能减少往返次数，但单次阻塞时间更长。',
    taskScanCount: {
      label: '任务 SCAN COUNT',
      hint: '搜索与前缀扫描这类扫到底任务的每批提示值。命中稀疏时回包小，调大能省往返。',
    },
    treeNodeLimit: {
      label: '树节点上限',
      hint: '已加载 Key 超过这个数就停止自动续扫，改为显示「加载更多」。',
    },
    confirmDelete: {
      label: '删除前确认',
      hint: '关闭后，删除 Key 与集合成员将不再弹出确认。',
    },
    ttlSoon: {
      label: '即将过期阈值',
      hint: 'TTL 低于这个秒数时，标签变成琥珀色。',
    },
    /** 输入框后的单位。 */
    seconds: '秒',
  },

  appearance: {
    lead: '语言、密度、字体与缩放。',
    language: {
      label: '界面语言',
      /** `auto` 的选项，括号里是此刻判定出的语言名（`LOCALE_NAMES`，用该语言自己的文字写）。 */
      auto: (resolved: string) => `跟随系统（${resolved}）`,
    },
    darkTheme: {
      label: '深色主题',
      hint: 'v0.1 只提供浅色主题。',
    },
    density: {
      label: '行高密度',
      hint: '影响 Key 树与数据表的行高。',
    },
    densities: {
      compact: '紧凑',
      standard: '标准',
      cozy: '宽松',
    },
    uiFont: {
      label: '界面字体',
      hint: '用于按钮、菜单、说明文字这类标注性内容。',
    },
    monoFont: {
      label: '等宽字体',
      hint: '用于 Key 名、字段、值、Stream ID 这类数据。',
    },
    /** 字体下拉框的第一项：不覆盖内置字体栈。 */
    defaultFont: '默认',
    zoom: {
      label: '界面缩放',
      current: (percent: number) => `当前 ${percent}%`,
    },
    /** 分节标题 */
    keyTree: 'Key 树',
    defaultView: {
      label: '默认视图',
      hint: '列表模式去掉缩进，只显示 Key 名与类型点。',
    },
    modes: {
      tree: '树形',
      list: '列表',
    },
    compactPaths: {
      label: '紧凑路径',
      hint: '把只有一个子节点的层级合并成一行，直到第一个有多个子节点的层级为止。',
    },
    indentGuides: {
      label: '缩进参考线',
      hint: '深度 ≥ 3 时靠它判断从属关系。',
    },
    treeTtl: {
      label: '显示 TTL 标记',
      hint: '每个 key 多一条 TTL 命令，与 TYPE 同批 pipeline。快过期的会标成琥珀色。',
    },
  },

  editor: {
    lead: 'STRING 值编辑器的行为。',
    wordWrap: {
      label: '自动换行',
      hint: '长行折回，不出现横向滚动。',
    },
    minimap: {
      label: '缩略图',
      hint: '右侧的代码缩略图，窄窗口下建议关闭。',
    },
    tabSize: '缩进宽度',
    formatJson: {
      label: '打开时格式化 JSON',
      hint: '识别出 JSON 时自动缩进。不会写回服务端，除非你点保存。',
    },
  },

  security: {
    lead: '凭据存储与已保存的连接。',
    keychain: '密码、SSH 口令、哨兵节点密码都存在操作系统的密钥链里， 连接配置文件中只留一个「是否已保存」的标志。',
    rsaUnsupported: 'RSA 私钥暂不可用：依赖的 Rust 加密库对 RUSTSEC-2023-0071 尚无修复版本。 SSH 请改用 Ed25519 或 ECDSA。',
    savedConnections: (n: number) => `已保存的连接（${count(n)}）`,
    /** 连接行上的小标：已在密钥链里存了密码。只读用 `common.readonly`。 */
    passwordTag: '密码',
  },

  viewer: {
    lead: '值的编解码能力。',
    /** 编解码器表的列 */
    columns: {
      codec: '编解码器',
      declared: '声明能力',
      status: '当前状态',
      detect: '自动识别',
    },
    implemented: '可用',
    notImplemented: '未实现',
    detectable: '在候选集里',
    manualOnly: '需手动指定',
    note: '四种压缩算法可解可编。序列化格式里 MessagePack 与 Protobuf 没有可靠的 魔数 —— 任意字节都可能是合法的 MessagePack，所以它们不进自动识别的候选， 只能手动指定。Python pickle 与 Java 序列化只做纯字节结构解析：不加载类、 不实例化对象，也不调用反序列化钩子；出于安全考虑，它们永远不会编码写回。 未实现的一律置灰并注明，而不是等到点下去才报错。',
  },

  formatter: {
    lead: '用外部程序处理值。值以十六进制写进临时文件后传给它。',
    command: {
      label: '命令',
      hint: '可执行文件的路径。',
    },
    params: {
      label: '参数模板',
      /** 占位符是格式化器参数模板里的字面量，不翻译。 */
      hint: '支持 {file} {key} {field} {score} {member} 占位符。',
    },
    timeout: '超时',
    /** 输入框后的单位 */
    ms: '毫秒',
    maxOutput: {
      label: '输出上限',
      hint: '超出部分会被截断。',
    },
    bytes: '字节',
    /** 扩展名用 `{code}` 标出。 */
    batRejected: 'Windows 上 {code}.bat{/code} 与 {code}.cmd{/code} 会被后端直接拒绝 —— 它们的参数转义规则容易被构造成命令注入。这条限制不可绕过。',
    /** 试运行分节 */
    trial: '试运行',
    sample: '示例值',
    run: '运行',
    noOutput: '(无输出)',
    runFailed: '格式化器运行失败',
  },

  shortcuts: {
    lead: 'v0.1 的快捷键是固定的，尚不支持自定义。',
    columns: {
      action: '操作',
      keys: '按键',
    },
    newKeyBrowser: '新建 Key 浏览器',
    newCli: '新建命令行',
    closeTab: '关闭当前标签页',
    refresh: '刷新当前视图',
    treeNavigation: '树内导航',
    cliHistory: '命令历史',
    deleteWord: '删除前一个词',
    clearScreen: '清屏',
    /** 紧跟在按键后面的限定，自带括号与（英文的）前导空格。 */
    notInInputs: '（输入框内不生效）',
    inCli: '（CLI 内）',
  },

  about: {
    project: '项目',
    homepage: '项目主页',
    license: '许可',
    /** 版权年份与署名照抄 LICENSE。 */
    mitNotice: 'Copyright © 2026 AoShizuku。本程序按「原样」提供，不附带任何担保。',
    thirdParty: {
      label: '第三方组件',
      hint: '下列组件各自的许可与版权声明随本程序一同分发。',
    },
    viewLicenses: '查看全文',
    openLicensesFailed: '打开第三方许可文件失败',
    /** CC BY 4.0 要求署名传达给运行程序的人：英文界面同样要有。 */
    codicon: {
      label: 'Codicon 图标字体',
      hint: '© Microsoft Corporation，依据 CC BY 4.0 授权，随 Monaco Editor 一同分发。',
    },
    licenseTerms: '许可条款',
  },

  update: {
    /** 分节标题：更新检查与恢复默认放在一起 */
    heading: '更新与重置',
    endpoint: {
      label: '更新检查地址',
      hint: '留空则不检查更新。',
    },
    check: '检查',
    checkFailed: '检查更新失败',
    /** 检查结果的标题，按 `UpdateCheckResult.status`。 */
    status: {
      available: (version: string) => `有新版本 ${version}`,
      notAvailable: '已是最新版本',
      notConfigured: '未配置更新地址',
      failed: '检查失败',
    },
    currentVersion: (version: string) => `当前版本 ${version}`,
    /** 打开发布页 */
    view: '查看',
  },

  reset: {
    label: '恢复默认设置',
    hint: '只影响界面偏好，不会动已保存的连接。',
    button: '恢复默认',
    confirmTitle: '恢复默认设置',
    confirmBody: '所有界面偏好会恢复到初始值。已保存的连接不受影响。',
    confirm: '恢复默认',
    done: '已恢复默认设置',
  },
} as const
