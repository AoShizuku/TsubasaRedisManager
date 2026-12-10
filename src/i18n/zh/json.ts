import { count } from '../helpers'

/**
 * JSON 查看器：两种视图、树的行、宽对象、本地筛选、面包屑、值抽屉、文本视图与「以文本编辑」。
 * 节点种类（object / array / string / number / boolean / null）是 JSON 的词，不翻译，不在这里。
 */
export default {
  /** 根节点在树里与面包屑上的名字 */
  root: '根',
  /** 空字符串的字段名：什么都不显示会像是漏了一格 */
  emptyName: '（空名）',
  /** 计数量词，见 doc/frontend/i18n.md「术语表」 */
  size: {
    fields: (n: number) => `${count(n)} 字段`,
    items: (n: number) => `${count(n)} 项`,
  },
  /** 超过成员值上限、没随窗口取回的字符串 */
  notFetched: '过大，未取回',

  /** 行状态 */
  state: {
    missing: '已不在',
    missingTitle: '展开之后，这个节点被别处删掉了',
    stale: '已过时',
    staleTitle: '读取的过程中这个节点被别处改过，对不上的值没有显示。刷新后重新读取。',
    unaddressable: '无法按路径访问',
    unaddressableTitle:
      '服务端不认由这个字段名拼出的路径，或者这个名字在有的服务端上会被悄悄读成另一个字段（如首尾是空白、含反斜杠），所以不按路径单独读写它',
  },

  /** 菜单、按钮与提示 */
  copyPath: '复制路径',
  pathCopied: '已复制路径',
  refreshNode: '刷新此节点',
  refreshFailed: '刷新节点失败',
  loadFailed: '读取 JSON 失败',
  reload: '重新读取',

  /** 宽对象：字段数超过默认门槛，没有列出名单 */
  wide: {
    summary: (n: number) => `共 ${count(n)} 个字段，超过默认上限，没有列出名单`,
    forceList: '仍然列出',
    forceFailed: '列出字段名单失败',
    openByName: '按名称打开…',
  },
  openByName: {
    title: '按名称打开字段',
    label: '字段名',
    missing: (name: string) => `没有名为 ${name} 的字段`,
    failed: '打开字段失败',
  },

  /** 对象下面的本地筛选行 */
  filter: {
    placeholder: (n: number) => `在 ${count(n)} 个字段名中筛选`,
    matched: (n: number, total: number) => `匹配 ${count(n)} / ${count(total)}`,
  },

  /** 「文本 / 树」视图切换 */
  view: {
    text: '文本',
    tree: '树',
    query: '查询',
    /** 根的估计大小超过以文本打开的上限：「文本」置灰的原因 */
    textBlocked: (memory: string, limit: string) => `文档约 ${memory}，超过以文本打开的上限 ${limit}，请在树里查看`,
    textUnavailable: (reason: string) => `「文本」不可用：${reason}`,
  },

  /** 文本视图（整份文档）与「以文本编辑」共用 */
  text: {
    saveRootTitle: '整份写回：保留 key 原有的过期时间',
    binaryTitle: '文档里有不是 UTF-8 的字符串，不能照这份文本保存',
    binaryBanner:
      '文档里有不是 UTF-8 的字符串，显示时换成了 �。照这份文本保存会把它们改掉，所以只读；要改请在树上按节点改。',
    staleDraft: '这份文档刚在树上改过，编辑器里的草稿基于改之前的内容：保存会用它整份覆盖。',
    discardTitle: '放弃未保存的改动？',
    discardBody: '编辑器里的改动还没有保存，重新读取会丢掉它们。',
    discard: '放弃改动',
    keyMissing: (name: string) => `在文本里没有找到字段 ${name}`,
    /** 保存时 key 已不在：草稿还留在编辑器里 */
    keyGone: '这个 Key 已不存在，或已不是 JSON：改动没有保存。可以先复制草稿，再重新检查这个 Key。',
    copyDraft: '复制草稿',
    draftCopied: '已复制草稿',
    recheckKey: '重新检查 Key',
    openTree: '在树里查看',
  },

  /** 树上的「以文本编辑」：子节点开对话框，无法按路径访问的字段打开父节点 */
  edit: {
    menu: '以文本编辑…',
    menuReadonly: '以文本查看…',
    inParent: '在父节点的文本中编辑…',
    inParentReadonly: '在父节点的文本中查看…',
    title: '以文本编辑',
    titleReadonly: '以文本查看',
    checking: '正在检查大小…',
    blocked: (memory: string, limit: string) => `这个节点约 ${memory}，超过以文本打开的上限 ${limit}，请在树里逐个节点查看`,
    unreachable: '这个字段的名字不能拼成路径，它的父节点又超过以文本打开的上限：在这个服务端上无法访问它。',
    note: '只写这一个节点，key 原有的过期时间不变。',
    discardBody: '编辑器里的改动还没有保存，关掉对话框会丢掉它们。',
  },

  /** 树上的写：修改值、新增字段、插入元素、删除 */
  write: {
    menu: {
      edit: '修改值…',
      addField: '新增字段…',
      append: '追加元素…',
      insertBefore: '在前面插入…',
      insertAfter: '在后面插入…',
      remove: '删除',
    },
    title: {
      edit: '修改值',
      addField: '新增字段',
      insert: '插入元素',
      append: '追加元素',
    },
    target: '位置',
    name: '字段名',
    value: '值',
    modeJson: 'JSON',
    modeString: '字符串',
    hintJson: '按 JSON 写：字符串带引号，数字、true、false、null、对象、数组照写。原样发送，不会重新排版或换算数字。',
    hintString: '直接输入字符串的内容，不用加引号和转义。',
    /** 插入的位置：新元素的下标 */
    insertAt: (index: number) => `插入到下标 ${index}，原来从这里起的各项往后挪一位`,
    appendAt: '追加到数组末尾',
    submit: {
      edit: '保存',
      addField: '新增',
      insert: '插入',
    },
    done: {
      edit: '已保存',
      addField: '已新增字段',
      insert: '已插入',
    },
    loadingFull: '正在加载完整值…',
    tooLongToEdit: (total: string) => `这个字符串有 ${total}，超过可以加载的上限，不能在这里修改`,
    binaryString: '这个字符串不是 UTF-8，文本框里改不了',
    containerEdit: '对象与数组的修改请用「以文本编辑」',
    unaddressable: '服务端无法按路径访问这个字段，请在父节点的文本中修改',
    keyGone: '这个 Key 已不存在，或已不是 JSON：没有写入。可以先复制输入，再重新检查这个 Key。',
    copyInput: '复制输入',
    inputCopied: '已复制输入',
    unaddressableName:
      '这个字段名不能按路径新增：服务端不认由它拼出的路径，或者它在有的服务端上会被写到别处（如首尾是空白、含反斜杠、/ 或 ~）。可以在这个对象的文本里加上它。',
    editInContainer: '在这个对象的文本中编辑…',
    /** 目标或父路径已不在 / 已变了种类：说明，并已重读 */
    targetGone: (reason: string) => `${reason}。已重新读取它所在的节点。`,
    removeTitle: '删除节点',
    /** 删完选中退到了父节点：键盘 Delete 不连着删它 */
    removeGuarded: '选中刚退回到父节点，Delete 不会接着删它。要删除它，请先移动一下选中，或从右键菜单删除。',
    /** 新增的字段摆不进行里（名单读取失败或还在读） */
    addedHidden: (name: string) => `已新增字段 ${name}，但它现在不在显示的名单里`,
    /** 字符串里有回车符：文本框会把它换成换行 */
    crString: '这个字符串里有回车符（\\r），文本框会把它换成换行、保存就丢了。已改用 JSON 写法，回车符写成 \\r。',
    crPasted: '粘贴的内容里有回车符（\\r），文本框已把它换成换行。要保留回车符，请改用 JSON 写法写成 \\r。',
  },

  /** JSONPath 查询（只读）。JSONPath 不翻译 */
  query: {
    placeholder: 'JSONPath，例如 $..price',
    run: '执行',
    useSelection: '用选中节点的路径',
    useSelectionTitle: '把树上选中节点的路径填进输入框，可以接着改',
    /** 树的右键菜单 */
    menu: '以此路径查询…',
    hint: '输入 JSONPath，按 Enter 执行。路径原样发给服务端：以 $ 开头的路径回所有匹配值组成的数组，旧式路径（如 .a）回值本身。',
    readonlyNote: '查询结果只读：服务端不返回每个匹配项的路径，结果对不回树上的节点。',
    /** 结果上方：这份结果是哪条路径查出来的（路径另起等宽显示） */
    result: '结果',
    failed: '查询失败',
    pathFailed: '取路径失败',
    truncated: (shown: string, total: string) =>
      `结果太大，只取回了前 ${shown}（共 ${total}）。截断的 JSON 不是合法的 JSON，所以没有排版。`,
    binary: '结果里有不是 UTF-8 的字符串，显示时换成了 �。',
    stale: '这份结果是在文档改动之前查的，重新执行可以看到最新的结果。',
  },

  /** 值抽屉 */
  drawer: {
    root: '根节点',
    field: (name: string) => `字段 ${name}`,
    item: (index: number) => `第 ${index} 项`,
    select: '选中一个节点查看它的值',
    container: '对象与数组在树里展开查看',
    pending: '正在读取这个节点…',
    missing: '这个节点已经不在了',
    stale: '这个节点已过时，刷新后再看',
    unaddressable: '无法按路径访问这个字段（服务端不认这个路径，或这个名字在有的服务端上会被读成另一个字段），读不到它的值',
  },
} as const
