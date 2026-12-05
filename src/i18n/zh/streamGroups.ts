import { count } from '../helpers'

/**
 * Stream 消费组：组、消费者、待确认消息及其对话框（StreamGroupsPanel、Stream*Dialog 里消费组的那几个、
 * StreamConsumerPicker、lib/streamGroups.ts）。
 *
 * 句中要加粗或等宽的部分用 `{b}…{/b}`、`{code}…{/code}` 标出，输入框的位置写 `{input}`，
 * 渲染时由 `MarkedText` 切开（标记见 `src/i18n/marks.ts`）。标记里只放数字与 ID：它们不会含有标记本身。
 */
export default {
  readonlyHint: '该连接为只读模式',
  groupGone: '消费组已不存在，可能刚被别处删除',
  consumerGone: '消费者已不存在，可能刚被别处删除',
  noConsumers: '这个组还没有消费者',
  noPending: '没有待确认消息',
  /** 两句话连写时句间的分隔：中文句号后不空格。 */
  sentenceGap: '',
  /** 确认框与对话框里的 ID 清单：只列开头几个，其余给条数。 */
  idsPreview: (head: string, more: number) => `${head}  …另 ${count(more)} 条`,
  /** 「消费者」列的「未活跃」：建出来之后从没成功交互过。 */
  inactiveNever: '从未',

  /** 页脚命令形状里的占位。 */
  command: {
    group: '<组名>',
    consumer: '<消费者>',
    ids: (n: number) => `<${count(n)} 个 ID>`,
  },

  /** 对话框共用的分节与字段。 */
  form: {
    target: '目标',
    group: '消费组',
    entries: '消息',
    entryCount: (n: number) => `${count(n)} 条`,
    claimTo: '认领给',
    claimFooter: '持有者与闲置时间改变，投递次数不变',
    claiming: '认领中…',
    /** 毫秒数换算后的时长，跟在输入框后面。 */
    durationAside: (duration: string) => `（${duration}）`,
    idPlaceholder: '<毫秒>-<序号>',
  },

  idleUnit: {
    seconds: '秒',
    minutes: '分钟',
    hours: '小时',
  },

  /** 输入校验，lib/streamGroups.ts 的 `parse*`。 */
  parse: {
    idleNotInteger: '闲置时间要填非负整数',
    idleTooLarge: '闲置时间太大',
    claimIdleNotInteger: '最小闲置时间要填非负整数（毫秒）',
    minIdleRequired: '要填最小闲置时间',
    minIdleNotInteger: '最小闲置时间要填非负整数',
    minIdleTooLarge: '最小闲置时间太大',
    limitRange: (max: number) => `最多认领条数要填 1 至 ${count(max)} 之间的整数`,
  },

  /** 返回数少于勾选数时，差额是怎么来的。 */
  shortfall: {
    ack: (missing: number) =>
      `另外 ${count(missing)} 条已经不在待确认列表里：可能刚被别处确认，或条目已被删除、在别人认领时被服务端清掉。`,
    claim: (missing: number) =>
      `另外 ${count(missing)} 条没有认领到：可能已被确认，或在读取之后被重新投递、被别人认领（闲置时间因此清零，不满足最小闲置时间），也可能条目已被删除。`,
    nack: (missing: number) => `另外 ${count(missing)} 条已经不在待确认列表里：可能刚被别处确认，没有释放。`,
  },

  /** 释放（XNACK）的三种模式，按 `StreamNackMode`。 */
  nackModes: {
    silent: {
      label: '释放，不计为失败',
      effect: '投递次数减一，撤销这次投递：像从没投递过一样。',
    },
    fail: {
      label: '释放，计为一次失败',
      effect: '投递次数不变：这次投递算数，按投递次数判断死信的消费者会把它计入重试。',
    },
    fatal: {
      label: '标记为永久失败',
      effect: '投递次数置为最大值（表里显示「永久失败」）：按投递次数判断死信的消费者会把它当成已超过任何重试上限。',
    },
  },

  /** 确认并删除（XACKDEL）的三种引用策略，按 `StreamRefPolicy`：写对其他组的影响。 */
  ackRefPolicies: {
    acked: {
      label: '只删其他组也都已确认的',
      effect: '其他消费组都已读到并确认的才删除；还有组没读到或没确认的，在这个组确认掉、条目留着，其他组不受影响。',
    },
    keepRef: {
      label: '确认并删除，保留其他组的引用',
      effect: '条目一律删除；其他组待确认列表里对它们的引用留着，那些组的消费者之后认领到的是空条目。',
    },
    delRef: {
      label: '确认并删除，移除其他组的引用',
      effect: '条目一律删除，并从所有组的待确认列表里移除对它们的引用：其他组还没处理完的这些消息一并丢弃，不会再投递。',
    },
  },

  /** 确认并删除之后的通知。 */
  ackDeleteNote: {
    title: (deleted: number) => `已确认并删除 ${count(deleted)} 条消息`,
    titleKept: (acked: number, deleted: number) => `已确认 ${count(acked)} 条消息，删除其中 ${count(deleted)} 条`,
    referenced: (referenced: number) =>
      `${count(referenced)} 条已确认，但还有其他消费组没读到或没确认，按策略保留在 Stream 里。`,
    missing: (missing: number) =>
      `${count(missing)} 条已经不在这个组的待确认列表里，没有确认也没有删除：可能刚被别处确认。`,
  },

  columns: {
    group: '消费组',
    consumer: '消费者',
    consumers: '消费者',
    pending: '待确认',
    entriesRead: '已读条目',
    entriesReadTitle: '这个组读过的条目数（entries-read）。回复里没有时显示 —',
    lag: '滞后',
    lagTitle: '还没投递给这个组的条目数（lag）。服务端算不出（例如删过条目）或回复里没有时显示 —',
    lastDeliveredId: '最后投递 ID',
    idle: '闲置',
    consumerIdleTitle: '服务端的 idle 原值：新版本是距上次尝试读取或认领，老版本是距上次被投递',
    inactive: '未活跃',
    inactiveTitle: '距上次成功读取或认领（inactive）。「从未」= 还没有成功过；回复里没有这一项时显示 —',
    owner: '持有者',
    entryIdleTitle: '距这条消息上次被投递或认领。被释放（XNACK）的写「可立即认领」',
    deliveries: '投递次数',
  },

  panel: {
    segmentConsumers: '消费者',
    segmentPending: '待确认消息',
    pickHint: '点选一个消费组，查看它的消费者与待确认消息',
    create: '新建消费组…',
    loadingGroups: '正在读取消费组…',
    groupsFailed: '消费组信息读取失败',
    noGroups: '这个 Stream 没有消费组',

    summaryLoading: '正在读取待确认汇总…',
    summaryFailed: '待确认汇总读取失败',
    summary: (total: number, minId: string, maxId: string) =>
      `待确认共 ${count(total)} 条，ID 范围 {code}${minId}{/code} … {code}${maxId}{/code}`,

    autoclaim: '认领闲置消息…',
    autoclaimTitle: '按闲置时间把整个组的待确认消息转给一个消费者',
    setId: '设置读取位置…',
    setIdTitle: '改这个组接下来从哪条消息开始收',
    destroy: '删除消费组',
    collapse: '收起详情',
    /** 入口被能力挡住时的一行说明；`action` 是入口按钮的文案。 */
    blocked: (action: string, reason: string) => `「${action}」不可用：${reason}`,

    loadingConsumers: '正在读取消费者…',
    consumersFailed: '消费者读取失败',
    showOwned: '查看持有的消息',
    deleteConsumer: '删除消费者',

    ownerFilter: '按持有者筛选',
    ownerAll: '全部',
    ownerOption: (name: string, pending: number) => `${name}（${count(pending)}）`,
    ownerGone: (name: string) => `${name}（已不存在）`,
    idleAtLeast: '闲置至少',
    idleAny: '不限',
    minIdle: '最小闲置时间',
    idleUnit: '闲置时间单位',
    /** 闲置输入不合法时，说清表里实际是什么筛选。 */
    idleInvalidUnfiltered: (reason: string) => `${reason}，表里仍是未按闲置筛选的结果`,
    idleInvalidKept: (reason: string, duration: string) => `${reason}，表里仍是闲置至少 ${duration}的结果`,
    loaded: (loaded: number) => `已加载 ${count(loaded)}`,
    loadedOfTotal: (loaded: number, total: number) => `已加载 ${count(loaded)} / 共 ${count(total)}`,
    /** 按闲置筛选时说出扫到了哪里。 */
    loadedScanned: (loaded: number, scannedTo: string) => `已加载 ${count(loaded)}，已查到 {code}${scannedTo}{/code}`,

    pendingFailed: '待确认消息读取失败',
    loadPendingFailed: '读取待确认消息失败',
    noMatchingPending: '没有符合筛选的待确认消息',
    loadingPending: '正在读取待确认消息…',
    scannedNoMatch: (scannedTo: string) => `查到 {code}${scannedTo}{/code} 为止，还没有符合筛选的待确认消息`,
    keepSearching: '继续查找',
    releasedOwner: '无持有者（已释放）',
    claimableNow: '可立即认领',
    claimableNowTitle: '最后投递时间被置 0：任何认领都能立刻拿到它',
    fatal: '永久失败',
    fatalTitle: '已被标记为永久失败（XNACK FATAL）',

    checked: (n: number) => `已选 {b}${count(n)}{/b} 条`,
    loadedScope: (loaded: number) => `仅限已加载的 ${count(loaded)} 条`,
    claim: '认领给…',
    nack: '释放…',
    ackDelete: '确认并删除…',
    ackDeleteTitle: '确认这些消息，并按策略删除 Stream 里的条目',
    ack: (n: number) => `确认 ${count(n)} 条`,

    tooMany: {
      ack: (max: number) => `一次最多确认 ${count(max)} 条消息`,
      claim: (max: number) => `一次最多认领 ${count(max)} 条消息`,
      nack: (max: number) => `一次最多释放 ${count(max)} 条消息`,
      ackDelete: (max: number) => `一次最多确认并删除 ${count(max)} 条消息`,
    },
    tooManyDetail: '请减少勾选。',

    ackConfirmTitle: '确认消息（XACK）',
    ackConfirmBody: (n: number, group: string) =>
      `这 ${count(n)} 条消息会从消费组「${group}」的待确认列表移除，之后不会再投递给这个组的任何消费者，` +
      '不可撤销。消息本身不删，仍留在 Stream 里。',
    ackFailed: '确认失败',
    acked: (n: number) => `已确认 ${count(n)} 条消息`,
    claimed: (n: number, consumer: string) => `已把 ${count(n)} 条消息认领给「${consumer}」`,
    released: (n: number) => `已释放 ${count(n)} 条消息`,
    markedFatal: (n: number) => `已把 ${count(n)} 条消息标记为永久失败`,
    nackIncomplete: '释放没有全部完成，已重新加载待确认消息',

    created: '已新建消费组',
    loadGroupsFailed: '读取消费组失败',
    setIdToTail: (group: string) => `已把消费组「${group}」的读取位置设为末尾`,
    setIdToHead: (group: string) => `已把消费组「${group}」的读取位置设为开头`,
    setIdToId: (group: string, id: string) => `已把消费组「${group}」的读取位置设为${id}`,

    destroyBody: (group: string, consumers: number) =>
      `消费组「${group}」会连同它的 ${count(consumers)} 个消费者与待确认列表一起删除，不可撤销。` +
      '它此刻没有待确认消息。消息本身不删，仍留在 Stream 里。',
    destroyBodyPending: (group: string, consumers: number, pending: number) =>
      `消费组「${group}」会连同它的 ${count(consumers)} 个消费者与待确认列表一起删除，不可撤销。` +
      `它此刻有 ${count(pending)} 条待确认消息，会随组一起丢弃，之后不会再投递给任何消费者。消息本身不删，仍留在 Stream 里。`,
    destroyFailed: '删除消费组失败',
    destroyed: '已删除消费组',

    loadConsumersFailed: '读取消费者失败',
    deleteConsumerBody: (consumer: string) => `消费者「${consumer}」没有待确认消息，删除后从这个组的消费者列表里移除。`,
    deleteConsumerBodyPending: (consumer: string, pending: number) =>
      `消费者「${consumer}」此刻持有 ${count(pending)} 条待确认消息。删除它会把这些消息直接从待确认列表抹掉，` +
      '不转给别的消费者，之后不会再投递给这个组的任何消费者，不可撤销。' +
      '要保留它们，先点这一行的「查看持有的消息」，勾选后认领给别的消费者。',
    deleteConsumerConfirmPending: (pending: number) => `删除并丢弃 ${count(pending)} 条待确认`,
    deleteConsumerFailed: '删除消费者失败',
    consumerDeleted: (consumer: string) => `已删除消费者「${consumer}」`,
    dropped: (dropped: number) => `随之丢弃 ${count(dropped)} 条待确认消息`,
    droppedMore: (dropped: number) =>
      `随之丢弃 ${count(dropped)} 条待确认消息（比删除前读到的多，这期间它又被投递了消息）`,
  },

  create: {
    title: '新建消费组',
    creating: '新建中…',
    name: '组名',
    namePlaceholder: '消费组名',
    nameTaken: '已有同名的消费组',
    nameHint: '名字按 UTF-8 编码，首尾空格也算在名字里。',
    start: '从哪里开始投递',
    tail: '只收以后的新消息',
    tailOption: '只收以后的新消息（{code}${/code}）',
    tailNote: 'Stream 里现有的消息都不会投递给这个组。',
    head: '从头投递全部现有消息',
    headOption: '从头投递全部现有消息（{code}0{/code}）',
    headNote: 'Stream 里现有的全部消息都会投递给这个组的消费者，之后的新消息也照常投递。',
    after: '从指定 ID 之后',
    afterId: '起始 ID',
    afterNote: 'ID 大于它的消息会投递给这个组，它本身和更早的不会。',
    footer: 'Key 不存在时报错，不会新建',
  },

  setId: {
    title: '设置读取位置',
    current: '当前位置',
    currentLag: (lag: number) => `（滞后 ${count(lag)} 条）`,
    currentHint: '最后一次投递给这个组的消息 ID（last-delivered-id），组接下来从它之后开始收',
    target: '新位置',
    id: '指定 ID',
    idInput: '新的读取位置',
    head: '回到开头',
    headOption: '回到开头（{code}0{/code}）',
    tail: '跳到末尾',
    tailOption: '跳到末尾（{code}${/code}）',
    effect: '后果',
    effectNone: '填好新位置后在这里说明会发生什么。',
    effectSame: '与当前位置相同，不会有变化。',
    effectBackToHead: (current: string) => `ID 不大于 {code}${current}{/code} 的消息会重新投递给这个组。`,
    effectBack: (target: string, current: string) =>
      `ID 大于 {code}${target}{/code}、不大于 {code}${current}{/code} 的消息会重新投递给这个组。`,
    effectForward: (current: string, target: string) =>
      `ID 大于 {code}${current}{/code}、不大于 {code}${target}{/code} 的消息，这个组再也收不到。`,
    effectTail: '还没投递给这个组的消息全部跳过，这个组再也收不到，之后只收新消息。',
    effectTailLag: (lag: number) => `打开时滞后 {b}${count(lag)}{/b} 条。`,
    effectUnknown: '当前位置认不出来，无法判断方向。',
    redeliverNote: '其中还在待确认列表里的，被重新读到时转给读到它的消费者，投递次数重置为 1。',
    pendingUntouched: '不改动待确认列表：已投递、未确认的消息照旧留在原持有者手里。',
    footer: '只改这个组下一次从哪里读',
    setting: '设置中…',
    submitBack: '往回调，重新投递',
    submitForward: '往前调，跳过这些消息',
    submitTail: '跳到末尾',
  },

  claim: {
    title: '认领待确认消息',
    minIdle: '最小闲置时间',
    minIdleRow: '只认领闲置至少 {input} 毫秒的',
    minIdleInput: '最小闲置时间（毫秒）',
    allReleasedNote: (duration: string) =>
      '勾选的都是已释放的消息：它们的最后投递时间是 0，不论这里填多少（不超过几十年）都认领得到。' +
      `默认填 ${duration}，是一道乐观检查：这期间被别人认领了的，闲置随之清零，不会被抢过来。` +
      '填 0 则不论闲置多久都认领。',
    defaultNote: (duration: string) =>
      `默认是勾选的消息里读取时看到的最小闲置时间（${duration}）。闲置只会增长，除非消息被重新投递或被别人认领，` +
      '所以这是一道乐观检查：只认领你看到之后没人动过的。填 0 则不论闲置多久都认领。',
    releasedNote: (released: number) => `其中 ${count(released)} 条已释放的不看这个值，都认领得到。`,
    submit: (n: number) => `认领 ${count(n)} 条`,
  },

  autoclaim: {
    title: '认领闲置消息',
    groupHint: '按 ID 顺序扫这个组的整个待确认列表，不看勾选：闲置够久的，不论现在由谁持有，都转给下面的消费者。',
    conditions: '条件',
    /** `{input}` 是闲置时间的输入框连同单位下拉。 */
    minIdleRow: '只认领闲置至少 {input} 的',
    required: '必填',
    minIdle: '最小闲置时间',
    idleUnit: '闲置时间单位',
    zeroNote: '填 0 会认领全部待确认消息，包括正在被处理的：原持有者处理完再确认时，消息已经在别人手里。',
    idleNote: '闲置是距这条消息上次被投递或认领的时间。被释放过（XNACK）的消息不论闲置多久都会被认领。',
    limitRow: '最多认领 {input} 条',
    limit: '最多认领条数',
    claimed: (n: number) => `已认领 ${count(n)} 条`,
    cleaned: (n: number) => `清理了 ${count(n)} 条已删除消息的悬空引用`,
    finished: '待确认列表已经扫完。',
    /** 「继续」是执行按钮的文案。 */
    unfinished: (cursor: string) =>
      `还没扫完：到了最多认领条数，或这一次的扫描上限。点「继续」从 {code}${cursor}{/code} 接着扫。`,
    rescan: '从头再扫一遍',
    submit: '认领',
    /** 命令形状后面注明它是循环执行的。 */
    loop: (command: string, limit: number) => `${command}（循环，至多 ${count(limit)} 条）`,
    loopUnknown: (command: string) => `${command}（循环，至多 … 条）`,
  },

  nack: {
    title: '释放待确认消息',
    mode: '怎么释放',
    always: '三种都会',
    alwaysOwner: '清掉持有者：这些消息不再属于任何消费者。',
    alwaysClaimable: '最后投递时间置 0：之后任何认领（认领给…、认领闲置消息…）都能立刻拿到它们，不论最小闲置时间。',
    alwaysHead: '排到待确认列表的头部，优先被再次投递。',
    alwaysKept: '不从待确认列表移除，消息本身也不删。',
    footer: '不在待确认列表里的不计',
    releasing: '释放中…',
    submit: (n: number) => `释放 ${count(n)} 条`,
    submitFatal: (n: number) => `标记 ${count(n)} 条为永久失败`,
  },

  ackDelete: {
    title: '确认并删除消息',
    thisGroup: '在这个组',
    thisGroupEffect:
      '这些消息从待确认列表移除，之后不会再投递给这个组的任何消费者，不可撤销（同「确认」）。三种策略都会先确认。',
    others: '条目与其他组',
    otherGroups: (otherGroups: number) => `这个 Stream 另有 {b}${count(otherGroups)}{/b} 个消费组。`,
    noOtherGroups: '这个 Stream 没有其他消费组，三种策略的结果相同：确认后删除条目。',
    footer: '删除的条目不可恢复',
    submit: (n: number) => `确认并删除 ${count(n)} 条`,
  },

  picker: {
    existing: '已有的消费者',
    option: (consumer: string, pending: number) => `${consumer}（待确认 ${count(pending)}）`,
    loading: '正在读取这个组的消费者…',
    failed: '读不到这个组的消费者，只能填名字。和已有消费者同名时就是认领给它。',
    newName: '新名字',
    newNamePlaceholder: '消费者名',
    newNameInput: '新的消费者名',
    sameName: '已有同名的消费者，会认领给它。',
    newNameHintUnknown: '名字按 UTF-8 编码，首尾空格也算在名字里；没有这个消费者时服务端会建出来。',
    newNameHint: '服务端会建出这个消费者。名字按 UTF-8 编码，首尾空格也算在名字里。',
  },
} as const
