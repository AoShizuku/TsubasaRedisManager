import { count } from '../helpers'

/** CLI、Monitor、Pub/Sub、内存分析标签页。 */
export default {
  /** Monitor 与订阅：清掉已收到的条目 */
  clear: '清空',
  /** 任务没能启动的 toast（`useTaskStream`），原因接在后面 */
  startFailed: '启动任务失败',

  cli: {
    clear: '清屏',
    empty: '输入 Redis 命令后回车执行。↑ / ↓ 翻历史。',
    /** 上一条还在飞的时候又按了回车 */
    busy: '上一条命令还在执行',
    /** 回显区的错误行，前面是 `(error) `；`command` 是被拦下的命令名 */
    readonlyBlocked: (command: string) => `只读模式：${command} 是写命令，已被拦截`,
  },

  monitor: {
    running: 'MONITOR 运行中',
    stopped: '已停止',
    pause: '暂停',
    resume: '继续',
    restart: '重新开始',
    count: (n: number) => `${count(n)} 条`,
    warning: 'MONITOR 会让服务端把每条命令都推送出来，在生产库上会显著拖慢吞吐。用完请停止。',
    /** 超出环形上限丢掉的条数。`kept` 是上限，照原样不加千分位 */
    dropped: (dropped: number, kept: number) => `已丢弃最早的 ${count(dropped)} 条，仅保留最近 ${kept} 条`,
    columns: {
      time: '时间',
      source: '来源',
      command: '命令',
    },
  },

  pubsub: {
    /** 订阅方式的分段按钮：SUBSCRIBE / PSUBSCRIBE */
    kind: {
      channel: '频道',
      pattern: '模式',
    },
    subscribe: '订阅',
    unsubscribe: '取消订阅',
    count: (n: number) => `${count(n)} 条`,
    empty: '填写频道或模式后订阅。订阅期间这个连接会被占用，无法执行其他命令。',
    needChannel: '请填写频道名',
    needPattern: '请填写匹配模式',
    columns: {
      channel: '频道',
      pattern: '匹配模式',
      message: '消息',
    },
  },

  memory: {
    patternPlaceholder: 'MATCH 模式',
    /** 工具条：「最小 [输入] 字节 · 上限 [输入]」，两个输入框夹在三段文字之间 */
    minSize: '最小',
    bytesLimit: '字节 · 上限',
    start: '开始分析',
    /** `total` 为 null 或 0 时只报已扫描数 */
    scanned: (processed: number, total: number | null) =>
      `已扫描 ${count(processed)}${total ? ` / ${count(total)}` : ''}`,
    empty: '设定范围后开始分析。MEMORY USAGE 是采样估算，不是精确值。',
    /** 底栏：`size` 是格式化好的字节数 */
    summary: (keys: number, size: string) => `${count(keys)} 个 Key，合计 ${size}`,
    sortNote: '结果按 MEMORY USAGE 的采样估算排序',
    columnMemory: '内存',
  },
} as const
