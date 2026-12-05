import { count } from '../helpers'

/**
 * 导入、导出对话框（`ImportDialog` / `ExportDialog`）与结束后的 toast（`lib/transfer.ts` 的 `transferToast`）。
 * 作用范围的文案在 `batch.scope`；任务的完成摘要（状态栏、任务详情）在 `tasks`。
 */
export default {
  /** 文件区：导出的「保存到」、导入的「文件」共用。 */
  file: {
    unset: '还没有选择文件',
    choose: '选择…',
    change: '更改…',
  },
  /** 系统文件对话框里的类型筛选。 */
  filters: {
    keyBackup: 'Key 备份 (CSV)',
    commandFile: '命令文件',
    allFiles: '所有文件',
  },

  export: {
    title: '导出 Key',
    saveTo: '保存到',
    /** 模式下数量未知，按钮不编数字。 */
    submit: '导出',
    submitCount: (n: number) => `导出 ${count(n)} 个 Key`,
    /** 命令预览里模式还空着时的占位。 */
    patternPlaceholder: '<模式>',
    note: '每个 Key 一行：序列化的值与剩余过期时间，可用「导入」原样恢复',
    pickFailed: '无法打开保存对话框',
  },

  import: {
    title: '导入',
    readonlyBanner: '该连接为只读模式，不能导入。导入会往库里写数据；要导入请在连接设置里关闭只读后重新打开。',
    format: '文件格式',
    keys: 'Key 备份（DUMP）',
    keysHint: '由「导出」生成的 CSV，每行一个 Key，按原来的值与剩余过期时间恢复',
    commands: '命令文件',
    /** 命令名用 `{code}` 标出，渲染成等宽。 */
    commandsHint:
      '纯文本，每行一条 Redis 命令，按顺序执行；失败的行记一次失败，其余照跑。 会改变会话状态的命令一律拒绝（如 {code}SELECT{/code}、{code}MULTI{/code}、 {code}SUBSCRIBE{/code}），{code}MULTI{/code} 到 {code}EXEC{/code} 的整块都不执行',
    file: '文件',
    existing: '已存在的 Key',
    replace: '覆盖已存在的 Key',
    replaceOn: '已存在的 Key 会被文件里的值整个替换，原来的值无法找回',
    replaceOff: '已存在的 Key 保持原样，计为「已跳过」',
    /** 页脚：按格式与覆盖开关说后果。 */
    noteOverwrite: '已存在的 Key 会被覆盖，不可撤销',
    noteKeys: '已存在的 Key 不会被改动',
    noteCommands: '文件里的命令会原样执行，请确认它的来源',
    /** 命令预览：命令文件没有固定的命令。 */
    commandsPreview: '<文件里的每一行，原样执行>',
    submit: '导入',
    submitOverwrite: '导入并覆盖已存在的 Key',
    submitCommands: '执行命令文件',
    pickKeys: '选择 Key 备份',
    pickCommands: '选择命令文件',
    pickFailed: '无法打开文件对话框',
    failed: '导入失败',
  },

  /**
   * 任务结束后的 toast。完成时各项用 ` · ` 连起来，零项省略；
   * 已跳过是第三态，导出时是 key 已经不在了，导入 Key 时是不覆盖、目标已存在。
   */
  toast: {
    /** 任务失败，按 `TransferKind`。 */
    failed: {
      export: '导出失败',
      importKeys: '导入失败',
      importCommands: '导入命令失败',
    },
    exported: (n: number) => `已导出 ${count(n)} 个 Key`,
    imported: (n: number) => `已导入 ${count(n)} 个 Key`,
    ranCommands: (n: number) => `已执行 ${count(n)} 条命令`,
    /** 导出取消不留文件，停下之前读出的 key 一并作废。 */
    exportStopped: '已停止导出，没有生成文件',
    /** 导入停下之前恢复 / 执行的已经落进库里了，要说出来。 */
    importStopped: (n: number) => `已停止，已导入 ${count(n)} 个 Key`,
    commandsStopped: (n: number) => `已停止，已执行 ${count(n)} 条命令`,
    skippedGone: (n: number) => `已跳过 ${count(n)} 个（已不存在）`,
    skippedExisting: (n: number) => `已跳过 ${count(n)} 个（已存在，未覆盖）`,
    failedKeys: (n: number) => `失败 ${count(n)} 个`,
    failedCommands: (n: number) => `失败 ${count(n)} 条`,
    /** 导入成功时的 detail：树不跟着刷新，新导入的 key 要重新扫描才出现。 */
    treeHint: 'Key 树是已加载的快照，重新扫描后显示新导入的 Key',
  },
} as const
