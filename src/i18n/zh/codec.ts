/**
 * 编解码器的解码链、可用性、往返自检与解析诊断（`lib/codec/`）。
 *
 * 解析诊断里的偏移、type code、opcode、类名、字段名都是数据，原样带进句子。
 * `fail(…)` 包在「不是 X 数据（偏移 N）：…」里，所以各格式的条目只写冒号后面那半句。
 */

/** 「编不回原来的字节」两处共用：保存理由与 ValueDrawer 的有损横幅，见 doc/frontend/codecs.md「Editable 的三种说法」。 */
const lossyPrefix = '解出来的结构编不回原来的字节'

export default {
  /** `chain.ts`：链的守卫与保存理由。 */
  chain: {
    terminal: '已经解出结构，结构不是字节，不能再套一层编解码器。要换一种解码，先撤销这一步。',
    /** `shown` / `total` 是 `formatBytes` 的读数。 */
    truncated: (shown: string, total: string) =>
      `值已截断（前 ${shown} / 共 ${total}），压缩与序列化格式都要完整字节才解得开`,
    lossyPrefix,
    saveLossy: (reason: string) => `${lossyPrefix}（${reason}），照这份呈现保存会改写这个值。`,
    saveNoEncoder: (reason: string) =>
      `${reason}。这个值本身没有问题，能解开看，但本工具不提供写回这一步。`,
    saveNoEditor:
      '这个值的结构完整可逆，数据本身没有问题；缺的是结构编辑器 —— 编辑器里是带类型标注的展示文本，不是能读回结构的格式，照着它保存会写坏这个值。',
    noStructEncoder: (codec: string) => `${codec} 还没有结构编辑器，这一层编不回去`,
  },

  /** `index.ts`：能不能跑、只读类的说法、往返自检。`codec` 是 `codecLabel` 的显示名。 */
  decode: {
    readonlyNoEncoder: (codec: string) =>
      `${codec} 只解码不编码：写回一个${codec}值等于制造一份会被别的程序加载并执行的载荷`,
    readonlyUnimplemented: (codec: string) =>
      `${codec} 只能做不实例化对象的只读解析（反序列化即执行），该解析器还没有实现`,
    unimplemented: (codec: string) => `${codec} 的解析器还没有实现`,
    cannotDecode: (codec: string) => `${codec} 无法解码`,
    reencodeFailed: '重新编码失败',
    reencodeLength: (original: number, reencoded: number) =>
      `重新编码后长度对不上（原 ${original} 字节，重编 ${reencoded} 字节）`,
    reencodeByte: (position: number) => `重新编码后第 ${position} 个字节对不上`,
  },

  /** `render.ts`：结构展示里的省略。 */
  render: {
    tooDeep: (n: number) => `… 嵌套过深，${n} 项未展开`,
    moreItems: (n: number) => `… 还有 ${n} 项未显示`,
  },

  /** 几种格式共用的诊断。 */
  parse: {
    nestingTooDeep: (max: number) => `嵌套超过 ${max} 层`,
    bytesShort: (missing: number) => `还差 ${missing} 个字节`,
    trailingBytes: (left: number) => `末尾还剩 ${left} 个字节没有解释`,
    unexpectedEnd: '数据到这里就没了',
    notFloatLiteral: (text: string) => `\`${text}\` 不是一个浮点字面量`,
    nodeLimit: (max: number) => `节点数超过 ${max}`,
  },

  /** `java.ts`。`hex` / `code` / `flags` 是已经格式化好的十六进制，不带 `0x`。 */
  java: {
    notJava: (offset: number, message: string) => `不是 Java 序列化数据（偏移 ${offset}）：${message}`,
    mutf8: {
      twoByteIncomplete: 'Modified UTF-8 的双字节字符没有写完',
      threeByteIncomplete: 'Modified UTF-8 的三字节字符没有写完',
      badContinuation: 'Modified UTF-8 的续字节格式不对',
      badLeadByte: (hex: string) => `Modified UTF-8 不认识起始字节 0x${hex}`,
    },
    badRestoreOffset: (offset: number) => `无法恢复到非法偏移 ${offset}`,
    badByteCount: (n: number) => `非法字节数 ${n}`,
    /** `what` 是 `label` 里的一项，或 `String` / `LongString`。 */
    negativeLength: (what: string, length: bigint) => `${what}声明了负长度 ${length}`,
    declaredBytesExceed: (what: string, declared: bigint, remaining: number) =>
      `${what}声明了 ${declared} 个字节，但只剩 ${remaining} 个`,
    /** 逐项分配之前的数量守卫，三种东西各一组。 */
    count: {
      field: {
        invalid: (n: number) => `字段数量是非法值 ${n}`,
        tooMany: (max: number) => `字段数量超过 ${max}`,
        overflow: (n: number) => `声明了 ${n} 字段，剩下的字节装不下`,
      },
      proxyInterface: {
        invalid: (n: number) => `proxy interface数量是非法值 ${n}`,
        tooMany: (max: number) => `proxy interface数量超过 ${max}`,
        overflow: (n: number) => `声明了 ${n} proxy interface，剩下的字节装不下`,
      },
      arrayElement: {
        invalid: (n: number) => `数组元素数量是非法值 ${n}`,
        tooMany: (max: number) => `数组元素数量超过 ${max}`,
        overflow: (n: number) => `声明了 ${n} 数组元素，剩下的字节装不下`,
      },
    },
    /** 句子的主语：哪一段读坏了。 */
    label: {
      className: '类名',
      fieldName: '字段名',
      proxyInterfaceName: 'proxy interface 名',
      classAnnotation: (cls: string) => `类 ${cls} 的 annotation`,
      externalData: (cls: string) => `Externalizable 类 ${cls} 的数据`,
      customData: (cls: string) => `类 ${cls} 的 custom data`,
    },
    handleLimit: (max: number) => `handle 数超过 ${max}`,
    snapshotLimit: (max: number) => `Java 序列化的 SC_WRITE_METHOD handle snapshot 超过 ${max} 项`,
    backtrackLimit: (max: number) => `Java 序列化的 SC_WRITE_METHOD 重复解析超过 ${max} 字节`,
    handleMissing: (handle: string) => `handle 0x${handle} 不存在或已经被 reset`,
    badMagic: (actual: string) => `stream magic 应该是 ac ed，实际是 ${actual}`,
    badVersion: (actual: string) => `stream version 应该是 00 05，实际是 ${actual}`,
    resetNested: 'TC_RESET 只能出现在顶层 content，不能嵌在对象或 annotation 里',
    endBlockDataStray: 'TC_ENDBLOCKDATA 出现在没有 annotation 的地方',
    expectedBlockData: '这里应该是 blockdata',
    blockDataNegativeLength: (length: number) => `TC_BLOCKDATALONG 声明了负长度 ${length}`,
    annotationUnterminated: (what: string) => `${what}缺少 TC_ENDBLOCKDATA`,
    annotationTooMany: (what: string, max: number) => `${what}的内容项超过 ${max}`,
    resetAsValue: 'TC_RESET 只能出现在 content 边界，不能代替一个字段值',
    blockDataAsValue: 'blockdata 不是对象值，只能出现在 stream / annotation 内容里',
    endBlockDataAsValue: 'TC_ENDBLOCKDATA 不能当对象值',
    unknownTypeCode: (code: string) => `不认识 type code 0x${code}`,
    classDescNesting: (max: number) => `class descriptor 嵌套超过 ${max} 层`,
    handleNotClassDesc: (handle: string) => `handle 0x${handle} 不是 class descriptor`,
    handleIncompleteClassDesc: (handle: string) => `handle 0x${handle} 指向尚未写完的 class descriptor`,
    unexpectedInClassDesc: (code: string) => `class descriptor 位置出现了 0x${code}`,
    nullClassDesc: {
      object: '对象的 class descriptor 不能是 null',
      array: '数组的 class descriptor 不能是 null',
      enum: '枚举的 class descriptor 不能是 null',
      class: 'Class的 class descriptor 不能是 null',
    },
    negativeFieldCount: (cls: string, n: number) => `类 ${cls} 声明了负字段数 ${n}`,
    /** `code` 是 `JSON.stringify` 过的字符。 */
    badFieldTypeCode: (code: string) => `字段 type code ${code} 不合法`,
    duplicateField: (cls: string, field: string) => `类 ${cls} 重复声明了字段 ${field}`,
    objectFieldsUnsorted: (cls: string) => `类 ${cls} 的对象字段没有按名称升序排列`,
    primitiveAfterObject: (cls: string) => `类 ${cls} 的 primitive 字段出现在对象字段之后`,
    primitiveFieldsUnsorted: (cls: string) => `类 ${cls} 的 primitive 字段没有按名称升序排列`,
    badObjectFieldDescriptor: (field: string, descriptor: string) =>
      `对象字段 ${field} 的 descriptor ${descriptor} 不合法`,
    badArrayFieldDescriptor: (field: string, descriptor: string) =>
      `数组字段 ${field} 的 descriptor ${descriptor} 不合法`,
    proxyInterfaceLimit: (n: number) => `proxy interface 数量 ${n} 超过 65535`,
    unknownFlags: (cls: string, flags: string) => `类 ${cls} 含未知 classDescFlags 0x${flags}`,
    badFlagCombination: (cls: string, flags: string) => `类 ${cls} 的 classDescFlags 组合 0x${flags} 不合法`,
    serializableAndExternalizable: (cls: string) => `类 ${cls} 同时标了 SC_SERIALIZABLE 与 SC_EXTERNALIZABLE`,
    writeMethodWithoutSerializable: (cls: string) => `类 ${cls} 的 SC_WRITE_METHOD 没有配 SC_SERIALIZABLE`,
    blockDataWithoutExternalizable: (cls: string) => `类 ${cls} 的 SC_BLOCK_DATA 没有配 SC_EXTERNALIZABLE`,
    enumBadFlags: (cls: string) => `枚举类 ${cls} 的 flags 组合不合法`,
    enumHasFields: (cls: string) => `枚举类 ${cls} 不应该声明序列化字段`,
    enumSuid: (cls: string) => `枚举类 ${cls} 的 SUID 应该是 0`,
    externalizableHasFields: (cls: string) => `Externalizable 类 ${cls} 不应该有默认字段表`,
    noFlagsHasFields: (cls: string) => `没有序列化 flags 的类 ${cls} 不应该有字段表`,
    superclassCycle: 'class descriptor 的父类链形成了环',
    superclassChainTooLong: (max: number) => `class descriptor 的父类链超过 ${max} 层`,
    /** String 对象读坏了：字段类型与枚举常量名各一组。 */
    stringRef: {
      fieldType: (handle: string) => `字段类型引用的 handle 0x${handle} 不是已经写完的 String`,
      enumConstantName: (handle: string) => `枚举常量名引用的 handle 0x${handle} 不是已经写完的 String`,
    },
    stringExpected: {
      fieldType: (code: string) => `字段类型应该是 String 或 String 引用，实际 type code 是 0x${code}`,
      enumConstantName: (code: string) =>
        `枚举常量名应该是 String 或 String 引用，实际 type code 是 0x${code}`,
    },
    proxySuperclass: 'dynamic proxy 的直接 superclass descriptor 必须是 java.lang.reflect.Proxy',
    arrayAsObject: (cls: string) => `数组类型 ${cls} 应该用 TC_ARRAY，不能用 TC_OBJECT`,
    leafWithoutFlags: (cls: string) => `TC_OBJECT 的最派生类 ${cls} 没有可用的序列化 flags`,
    externalizableProtocol1: (cls: string) =>
      `Externalizable 类 ${cls} 使用 protocol 1，缺少可机械解析的结束边界`,
    enumAsObject: (cls: string) => `枚举类 ${cls} 应该用 TC_ENUM，不能用 TC_OBJECT`,
    externalizableNotLeaf: (cls: string) =>
      `Externalizable 类 ${cls} 不是最派生类，无法按普通 classdata 读取`,
    chainWithoutFlags: (cls: string) => `TC_OBJECT 的 classdata 链包含没有序列化 flags 的类 ${cls}`,
    tooManyLayouts: (cls: string, max: number) => `类 ${cls} 的默认字段布局超过 ${max} 种`,
    tooManyBoundaries: (cls: string, max: number) =>
      `类 ${cls} 的 defaultWriteObject 插入点超过 ${max} 个`,
    /** `cause` 是第一个失败分支的诊断，可能为空。 */
    noUniqueBoundary: (cls: string, cause: string) =>
      `类 ${cls} 的 SC_WRITE_METHOD 数据找不到唯一的默认字段边界${cause ? `；${cause}` : ''}`,
    ambiguousLayouts: (cls: string) =>
      `类 ${cls} 的多个默认字段布局会留下不同的游标或 handle 状态，拒绝猜测`,
    unknownFieldTypeCode: (field: string, code: string) => `字段 ${field} 的 type code ${code} 不认识`,
    arrayFlags: 'TC_ARRAY 的 class descriptor flags 应该只有 SC_SERIALIZABLE',
    arrayFieldsOrSuperclass: 'TC_ARRAY 的 class descriptor 不能有字段或 superclass',
    arrayNotArrayType: (cls: string) => `TC_ARRAY 的 class descriptor ${cls} 不是数组类型`,
    arrayNegativeLength: (cls: string, n: number) => `数组 ${cls} 声明了负长度 ${n}`,
    primitiveArrayInvalidLength: (cls: string, n: number) => `数组 ${cls}长度是非法值 ${n}`,
    primitiveArrayOverflow: (cls: string, n: number) => `数组 ${cls}声明了 ${n} 项，剩下的字节装不下`,
    badComponentDescriptor: (cls: string) => `数组 ${cls} 的 component descriptor 不合法`,
    enumWithoutFlag: (cls: string) => `TC_ENUM 的 class descriptor ${cls} 没有 SC_ENUM`,
    nestedException: 'Java 序列化的 TC_EXCEPTION 里面不能再嵌 TC_EXCEPTION',
    exceptionNeedsThrowable: 'TC_EXCEPTION 后面应该是一个 TC_OBJECT Throwable',
  },

  /** `msgpack.ts`。解码的诊断包在 `notMsgpack` 里；编码的会当往返自检的理由显示。 */
  msgpack: {
    notMsgpack: (offset: number, message: string) => `不是 MessagePack 数据（偏移 ${offset}）：${message}`,
    arrayOverflow: (n: number) => `声明了 ${n} 项，剩下的字节装不下`,
    mapOverflow: (n: number) => `声明了 ${n} 对键值，剩下的字节装不下`,
    neverUsed: '0xc1 在 spec 里标着 never used',
    unknownHeader: (hex: string) => `没有 0x${hex} 这种头字节`,
    intRange: '整数超出 MessagePack 的 int64 / uint64 范围',
    float32Lossy: (value: number) => `${value} 在 float32 里存不下，改成 float64 才不会丢精度`,
    stringTooLong: (n: number) => `字符串太长：${n} 字节`,
    binaryTooLong: (n: number) => `二进制太长：${n} 字节`,
    arrayTooLong: (n: number) => `数组太长：${n} 项`,
    mapTooLong: (n: number) => `map太长：${n} 项`,
    extTypeRange: (code: number) => `ext 的 type 是一个有符号字节，${code} 装不进去`,
    extTooLong: (n: number) => `ext 太长：${n} 字节`,
    noPhpOrProtobuf: 'MessagePack 里没有 PHP 的类 / protobuf 字段这种东西',
    noTupleOrCall: 'MessagePack 里没有 tuple / 构造调用这种东西',
    noJava: 'MessagePack 里没有 Java class / handle / blockdata 这种东西',
  },

  /** `php.ts`。 */
  php: {
    notPhp: (offset: number, message: string) => `不是 PHP serialize 数据（偏移 ${offset}）：${message}`,
    /** `token` 是带反引号的字面 token，如 `` `;` ``。 */
    expected: (token: string) => `这里应该是 ${token}`,
    lengthTooLong: '长度比整段数据还长',
    expectedLength: '这里应该是一个长度',
    expectedInt: '这里应该是一个整数',
    intRange: '整数超出 int64',
    notUtf8: {
      className: '类名不是合法 UTF-8',
      enumName: 'enum 名不是合法 UTF-8',
    },
    badEscape: '`\\` 后面应该是两位十六进制',
    floatTooLong: '浮点字面量太长',
    arrayKeyType: '数组的 key 只能是整数或字符串',
    boolDigit: '布尔只能是 0 或 1',
    enumNoColon: 'enum 名里没有冒号',
    refIndex: '引用编号从 1 开始',
    unknownToken: (token: string) => `没有 \`${token}\` 这种 token`,
    keyType: 'PHP 数组的 key 只能是整数或字符串',
    refOrder: 'R: / r: 引用的编号依赖序列化时的遍历顺序，重建出来会指错值',
    enumHasProperties: 'enum 只有类名与 case 名，没有属性',
    customOpaque: 'C: 的内容是类自己写的原始字节，格式不自描述，改了没法确认还成不成立',
    intRangePhp: '整数超出 PHP 的 int64',
    noProtobufOrExt: 'PHP serialize 里没有 protobuf 字段 / msgpack ext 这种东西',
    noTupleOrCall: 'PHP serialize 里没有 tuple / 构造调用这种东西',
    noJava: 'PHP serialize 里没有 Java class / handle / blockdata 这种东西',
  },

  /** `pickle.ts`。`opcode` 是 pickle 的 opcode 名，原样。 */
  pickle: {
    notPickle: (offset: number, message: string) => `不是 pickle 数据（偏移 ${offset}）：${message}`,
    nestingTooDeep: (max: number) => `不是 pickle 数据：嵌套超过 ${max} 层`,
    declaredBytesExceed: (declared: number | bigint, remaining: number) =>
      `声明了 ${declared} 个字节，但只剩 ${remaining} 个`,
    /** 句子的主语：protocol 0 的哪一个文本参数。 */
    label: {
      argument: (opcode: string) => `${opcode} 的参数`,
      moduleName: (opcode: string) => `${opcode} 的模块名`,
      attributeName: (opcode: string) => `${opcode} 的属性名`,
    },
    lineTooLong: (what: string) => `${what}太长`,
    lineUnterminated: (what: string) => `${what}没有以换行结束`,
    stringUnquoted: 'STRING 的参数必须用引号括起来',
    stringTrailingBackslash: 'STRING 的内容以一个落单的反斜杠结束',
    badHexEscape: '`\\x` 后面应该是两位十六进制',
    /** `escape` 是 `u` 或 `U`。 */
    badUnicodeEscape: (escape: string, width: number) => `\`\\${escape}\` 后面应该是 ${width} 位十六进制`,
    codePointRange: '码位超出 Unicode 范围',
    stackEmptyPop: '栈空了，但这个 opcode 还要取一个值',
    popPastMark: '这个 opcode 取值时越过了 MARK',
    stackEmptyPeek: '栈空了，但这个 opcode 还要看一眼栈顶',
    missingMark: '这里需要一个 MARK，但前面没有',
    memoMissing: (index: number) => `memo 里没有编号 ${index}`,
    /** `actual` 是 `Node.t`。 */
    appendTarget: (actual: string) => `APPEND 的目标应该是一个 list，实际是 ${actual}`,
    setItemsUnpaired: 'SETITEMS 的键与值没有配成对',
    setItemTarget: (actual: string) => `SETITEM 的目标应该是一个 dict，实际是 ${actual}`,
    addItemsTarget: (actual: string) => `ADDITEMS 的目标应该是一个 set，实际是 ${actual}`,
    buildTarget: (actual: string) => `BUILD 的目标应该是一个对象，实际是 ${actual}`,
    buildTwice: '同一个对象上有两次 BUILD',
    notCallable: (actual: string) => `这里应该是一个可调用对象，实际是 ${actual}`,
    expectedString: (what: string, actual: string) => `${what}应该是字符串，实际是 ${actual}`,
    stopStack: (n: number) => `STOP 时栈上有 ${n} 个值，应该恰好一个`,
    stopTrailing: (n: number) => `STOP 之后还剩 ${n} 个字节没有解释`,
    unknownProtocol: (version: number) => `protocol ${version} 还不认识`,
    dictUnpaired: 'DICT 的键与值没有配成对',
    markLimit: (max: number) => `MARK 超过 ${max} 层`,
    argsNotTuple: (opcode: string, actual: string) => `${opcode} 的参数应该是一个 tuple，实际是 ${actual}`,
    objWithoutClass: 'OBJ 后面没有类',
    outOfBand:
      'protocol 5 的带外缓冲（out-of-band buffer）把数据放在字节流之外，需要额外的传输通道才能读 —— Redis 里存不下这种值',
    unknownOpcode: (hex: string) => `没有 0x${hex} 这个 opcode`,
    badInt: (text: string, opcode: string) => `\`${text}\` 不是 ${opcode} 该有的整数`,
    badMemoIndex: (text: string) => `\`${text}\` 不是一个 memo 编号`,
  },

  /** `protobuf.ts`。`wire` 是 wire type 的名字（`varint` / `fixed64` / `fixed32`）或编号。 */
  protobuf: {
    notProtobuf: (offset: number, message: string) => `不是 Protobuf 数据（偏移 ${offset}）：${message}`,
    varintOverflow: 'varint 的值超出 64 位',
    varintTooLong: (max: number) => `varint 超过 ${max} 个字节`,
    groupUnterminated: (field: number) => `字段 #${field} 的 group 没有结束标记`,
    tagTooLarge: 'tag 超出 32 位，字段号不可能这么大',
    strayEndGroup: (field: number) => `#${field} 的 group 结束标记没有对应的开始标记`,
    groupMismatch: (opened: number, closed: number) => `group 是 #${opened} 开的，结束标记却写着 #${closed}`,
    fieldNumberRange: (field: number, min: number, max: number) => `字段号 ${field} 不在 ${min}..${max} 里`,
    lengthPrefixOverflow: (declared: bigint, left: number) => `长度前缀说有 ${declared} 个字节，只剩 ${left} 个`,
    undefinedWireType: (wire: number) => `wire type ${wire} 没有定义`,
    notInt: (field: number, wire: string, actual: string) => `字段 #${field}（${wire}）装的是整数，不是 ${actual}`,
    intRange: (field: number, wire: string, max: bigint) => `字段 #${field}（${wire}）的值要在 0..${max} 之间`,
    lenPayloadType: (actual: string) => `wire type 2 装的是嵌套 message / 字符串 / 字节，不是 ${actual}`,
    notField: (actual: string) => `Protobuf 的 message 每一项都得是字段，这里是 ${actual}`,
    groupType: (field: number, actual: string) => `字段 #${field}（group）装的是一串字段，不是 ${actual}`,
    loneWireType: (field: number, wire: number) => `字段 #${field} 的 wire type ${wire} 不能单独出现`,
    topLevel: (actual: string) => `Protobuf 的顶层是一个 message（字段的数组），不是 ${actual}`,
  },
} as const
