import { count } from '../helpers'

/** Key 标签页与 String / Hash / List / Set / ZSet 查看器、值抽屉、解码链选择。 */
export default {
  /* ── 各查看器共用 ── */
  reading: '正在读取…',
  addFailed: '新增失败',
  valueDetails: '值详情',
  /* Set / ZSet 共用 */
  addMember: '新增成员',
  deleteMember: '删除成员',
  memberDetails: '成员详情',
  /** Set / ZSet 的抽屉没有重取入口时的原因 */
  memberNoTarget:
    '集合成员没有独立的定位符，无法重取完整值 —— 成员本身就是值，要精确定位它得先有完整成员。',
  /** 编辑器 / 抽屉里装的是解出来的结构 */
  structTag: '结构',
  truncatedTag: '截断',
  field: '字段',
  value: '值',
  member: '成员',
  score: '分数',

  /** `keyTypes.ts`：类型名不翻译，只有未知类型与元素计数是文字 */
  type: {
    unknown: '未知',
    /** 元信息头的元素计数 `9 字段` / `24 成员`，数字加粗（`{b}…{/b}`） */
    size: {
      string: (n: number) => `{b}${count(n)}{/b} 字节`,
      hash: (n: number) => `{b}${count(n)}{/b} 字段`,
      list: (n: number) => `{b}${count(n)}{/b} 元素`,
      set: (n: number) => `{b}${count(n)}{/b} 成员`,
      zset: (n: number) => `{b}${count(n)}{/b} 成员`,
      stream: (n: number) => `{b}${count(n)}{/b} 条目`,
      /** JSON 按根的种类出量词；数字、布尔、null 没有大小 */
      json: {
        object: (n: number) => `{b}${count(n)}{/b} 字段`,
        array: (n: number) => `{b}${count(n)}{/b} 项`,
        string: (n: number) => `{b}${count(n)}{/b} 字节`,
      },
      unknown: (n: number) => `{b}${count(n)}{/b} 项`,
    },
  },

  /** KeyTab：元信息头、失效态 */
  key: {
    vanishedTitle: '该 Key 已不存在',
    vanishedBody: '它可能已经过期，或者被其他客户端删除了。',
    recheck: '重新检查',
    closeTab: '关闭标签页',
    renamePlaceholder: '新的 Key 名（文本）',
    encoding: '编码',
    rename: '重命名',
    moreActions: '更多操作',
    unknownType: '未知类型',
    copiedBase64: '已复制为 base64',
    copiedName: '已复制 Key 名',
    renamed: '已重命名',
    renameFailed: '重命名失败',
  },

  /** 集合类视图共用的工具条 */
  toolbar: {
    search: '搜索',
    loaded: (n: number) => `已加载 ${count(n)}`,
    loadedOf: (n: number, total: number) => `已加载 ${count(n)} / ${count(total)}`,
  },

  string: {
    plainText: '纯文本',
    bitmap: '位图',
    bitmapCodecBlocked: '位图按服务端原始字节解释，不经过编解码',
    bitmapDirty: '编辑器里有未保存的改动：先保存，或刷新放弃改动，再切到位图',
    bitmapTitle: '把值的原始字节铺成位网格，逐位查看与修改',
    format: '格式化',
    formatJson: '格式化 JSON',
    formatInBitmap: '位图模式下不适用',
    bitmapNoSave: '逐位写入，无需保存',
    savedReencoded: (chain: string) => `已按 ${chain} 重新编码并保存`,
    /** `KEEPTTL` 与脚本都不可用：两条原因并列 */
    keepTtlBlocked: (keepTtl: string, scripting: string) => `${keepTtl}；${scripting}`,
    saveBlocked: (reason: string) => `「保存」不可用：${reason}`,
    truncatedTitle: '值已被截断，保存会丢掉未显示的部分',
    binaryTitle: '这一层不是 UTF-8，编辑器里显示的是十六进制',
    reencodeTitle: (chain: string) => `保存会按 ${chain} 重新编码后写回`,
    /** `reason` 是 `saveBlockedReason` 给的整句，自带句号 */
    structReadonly: (reason: string) => `${reason}编辑器已切换为只读。`,
    truncatedBanner: (shown: string, total: string) =>
      `这个值太大，只显示了前 ${shown}（共 ${total}）。为避免截断后保存把剩下的部分丢掉，编辑器已切换为只读。`,
    binaryLayerBanner:
      '解出来的这一层不是合法 UTF-8，上面显示的是十六进制。照着这串十六进制保存等于把它当成值写进去，所以编辑器已切换为只读 —— 请再套一层编解码器，或切到「位图」逐位修改，或改用命令行写入。',
    binaryValueBanner:
      '这个值不是合法 UTF-8，上面显示的是十六进制。照着这串十六进制保存等于把它当成值写进去，所以编辑器已切换为只读 —— 请再套一层编解码器，或切到「位图」逐位修改，或改用命令行写入。',
    moreLines: (n: number) => `还有 ${count(n)} 行，编辑器就绪后显示`,
  },

  hash: {
    ttlColumn: '过期',
    searchPlaceholder: '在字段名中搜索',
    add: '新增字段',
    edit: '编辑字段',
    deleteTitle: '删除字段',
    fieldTtlFailed: '设置字段过期时间失败，部分字段可能已经改了',
    drawerTitle: (field: string) => `字段 ${field}`,
    drawerTitleRemaining: (field: string, ttl: string) => `字段 ${field} · 剩余 ${ttl}`,
    drawerTitleTtl: (field: string, state: string) => `字段 ${field} · ${state}`,
    binaryFieldName: '字段名不是 UTF-8，编辑框里显示的是十六进制',
    editHint: '在值详情里解码后再改，或走 CLI 标签页。',
    keepTtlNote: '保存会保留该字段原有的过期时间；改名后的字段沿用原来的到期时刻。',
    selected: (n: number) => `已选 {b}${count(n)}{/b} 个字段`,
    loadedOnly: (n: number) => `仅限已加载的 ${count(n)} 个字段`,
    setTtl: '设置过期时间…',
  },

  list: {
    append: '追加',
    appendTail: '从尾部追加',
    insertHead: '从头部插入',
    insertFailed: '插入失败',
    item: (index: number) => `第 ${index} 项`,
    editItem: (index: number) => `编辑第 ${index} 项`,
    editHint: '在值详情里加载完整值或解码后查看，修改请走 CLI 标签页。',
    deleteTitle: '删除该项',
    deleteBlocked: (reason: string) => `「删除」不可用：${reason}`,
    gone: '该位置已经不存在，列表可能刚被别处改过',
  },

  set: {
    searchPlaceholder: '在成员中搜索',
  },

  zset: {
    editScore: '修改分数',
    editMember: '编辑成员',
    invalidScore: '分数必须是数字，或 inf / -inf',
  },

  /** 值详情抽屉与表格里的单行预览 */
  drawer: {
    expand: '展开',
    collapse: '收起',
    selectRow: '选中一行查看完整值',
    truncated: (shown: string, total: string) => `这个值太大，只取回了前 ${shown}（共 ${total}）。`,
    /** 截断到 0 字节：随列表一个字节都没取（JSON 树里超过成员值上限的字符串） */
    omitted: (total: string) => `这个值有 ${total}，超过了随列表读取的上限，没有取回。`,
    needFullBytes: '压缩与序列化格式都要完整字节才解得开。',
    noTarget: '这个值没有可以用来重取的定位符。',
    loadFull: '加载完整值',
    loadFullFailed: '加载完整值失败',
    lossy: (reason: string) => `解出来的结构编不回原来的字节（${reason}），下面这份呈现是有损的。`,
    stillTruncated: '值超过 8 MB，取回的仍然是截断值',
    fullLoaded: '已加载完整值',
    previewTruncated: '值过大，只取回了前一段',
  },

  /** CodecPicker：单 key 的解码链 */
  codec: {
    button: '编码',
    detect: '自动识别',
    caption: '编解码器',
    notImplemented: '未实现',
    decoded: (chain: string) => `已按 ${chain} 解码`,
    decodeFailed: (codec: string) => `${codec} 解码失败`,
    noneDetected: '没有识别出已支持的编码',
    detectFailed: '自动识别失败',
    undo: (codec: string) => `撤销 ${codec}`,
    reset: '还原原始值',
  },

  /** `lib/codecs.ts`：编解码器名称（只有这一个需要翻译）与能力表的说法 */
  codecs: {
    javaSerialize: 'Java 序列化',
    roundTrip: '可解可编',
    decodeOnly: '只能解码',
    unsupported: '暂不支持',
  },
} as const
