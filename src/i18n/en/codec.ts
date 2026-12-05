import type { Messages } from '../types'
import { count, plural } from '../helpers'

/* 诊断里的长度可能是 bigint（声明的 64 位长度），千分位照样用 en-US。 */
const num = (value: number | bigint) =>
  typeof value === 'bigint' ? value.toLocaleString('en-US') : count(value)
const bytes = (n: number | bigint) => `${num(n)} ${plural(Number(n), 'byte', 'bytes')}`
const remain = (n: number) => `${num(n)} ${plural(n, 'remains', 'remain')}`

const lossyPrefix = "The decoded structure can't be encoded back to the original bytes"

const codec: Messages['codec'] = {
  chain: {
    terminal:
      "Already decoded into a structure. A structure isn't bytes, so no further codec can be applied; to decode it differently, undo this step first.",
    truncated: (shown, total) =>
      `The value is truncated (first ${shown} of ${total}); compressed and serialized formats need the complete bytes to decode`,
    lossyPrefix,
    saveLossy: (reason) => `${lossyPrefix} (${reason}); saving this view would rewrite the value.`,
    saveNoEncoder: (reason) =>
      `${reason}. The value itself is fine and can be decoded for viewing, but this tool doesn't write it back.`,
    saveNoEditor:
      "This value's structure round-trips cleanly and the data itself is fine; what's missing is a structure editor. The editor holds display text with type annotations, not a format that can be read back into a structure, so saving it would corrupt the value.",
    noStructEncoder: (codecName) => `${codecName} has no structure editor yet, so this layer can't be encoded back`,
  },

  decode: {
    readonlyNoEncoder: (codecName) =>
      `${codecName} is decode-only: writing back a ${codecName} value would mean crafting a payload that other programs load and execute`,
    readonlyUnimplemented: (codecName) =>
      `${codecName} can only be parsed read-only, without instantiating objects (deserializing means executing code), and that parser isn't implemented yet`,
    unimplemented: (codecName) => `The ${codecName} parser isn't implemented yet`,
    cannotDecode: (codecName) => `Failed to decode as ${codecName}`,
    reencodeFailed: 're-encoding failed',
    reencodeLength: (original, reencoded) =>
      `length differs after re-encoding (${bytes(original)} originally, ${bytes(reencoded)} re-encoded)`,
    reencodeByte: (position) => `byte ${count(position)} differs after re-encoding`,
  },

  render: {
    tooDeep: (n) => `… nested too deep, ${count(n)} ${plural(n, 'item', 'items')} not expanded`,
    moreItems: (n) => `… ${count(n)} more ${plural(n, 'item', 'items')} not shown`,
  },

  parse: {
    nestingTooDeep: (max) => `nesting deeper than ${count(max)} levels`,
    bytesShort: (missing) => `data ends ${bytes(missing)} short`,
    trailingBytes: (left) => `${bytes(left)} left unparsed at the end`,
    unexpectedEnd: 'unexpected end of data',
    notFloatLiteral: (text) => `\`${text}\` isn't a float literal`,
    nodeLimit: (max) => `more than ${count(max)} nodes`,
  },

  java: {
    notJava: (offset, message) => `Not Java serialization data (offset ${offset}): ${message}`,
    mutf8: {
      twoByteIncomplete: 'incomplete two-byte Modified UTF-8 character',
      threeByteIncomplete: 'incomplete three-byte Modified UTF-8 character',
      badContinuation: 'malformed Modified UTF-8 continuation byte',
      badLeadByte: (hex) => `unknown Modified UTF-8 lead byte 0x${hex}`,
    },
    badRestoreOffset: (offset) => `can't restore to invalid offset ${offset}`,
    badByteCount: (n) => `invalid byte count ${n}`,
    negativeLength: (what, length) => `${what} declares a negative length ${length}`,
    declaredBytesExceed: (what, declared, remaining) =>
      `${what} declares ${bytes(declared)}, but only ${remain(remaining)}`,
    count: {
      field: {
        invalid: (n) => `invalid field count ${n}`,
        tooMany: (max) => `more than ${count(max)} fields`,
        overflow: (n) =>
          `declares ${count(n)} ${plural(n, 'field', 'fields')}, more than the remaining bytes can hold`,
      },
      proxyInterface: {
        invalid: (n) => `invalid proxy interface count ${n}`,
        tooMany: (max) => `more than ${count(max)} proxy interfaces`,
        overflow: (n) =>
          `declares ${count(n)} ${plural(n, 'proxy interface', 'proxy interfaces')}, more than the remaining bytes can hold`,
      },
      arrayElement: {
        invalid: (n) => `invalid array element count ${n}`,
        tooMany: (max) => `more than ${count(max)} array elements`,
        overflow: (n) =>
          `declares ${count(n)} ${plural(n, 'array element', 'array elements')}, more than the remaining bytes can hold`,
      },
    },
    label: {
      className: 'class name',
      fieldName: 'field name',
      proxyInterfaceName: 'proxy interface name',
      classAnnotation: (cls) => `annotation of class ${cls}`,
      externalData: (cls) => `data of Externalizable class ${cls}`,
      customData: (cls) => `custom data of class ${cls}`,
    },
    handleLimit: (max) => `more than ${count(max)} handles`,
    snapshotLimit: (max) =>
      `Java serialization: SC_WRITE_METHOD handle snapshots exceed ${count(max)} entries`,
    backtrackLimit: (max) => `Java serialization: SC_WRITE_METHOD re-parsing exceeds ${bytes(max)}`,
    handleMissing: (handle) => `handle 0x${handle} doesn't exist or has been reset`,
    badMagic: (actual) => `stream magic should be ac ed, found ${actual}`,
    badVersion: (actual) => `stream version should be 00 05, found ${actual}`,
    resetNested: 'TC_RESET can only appear in top-level content, not inside an object or annotation',
    endBlockDataStray: 'TC_ENDBLOCKDATA outside any annotation',
    expectedBlockData: 'expected blockdata here',
    blockDataNegativeLength: (length) => `TC_BLOCKDATALONG declares a negative length ${length}`,
    annotationUnterminated: (what) => `${what} is missing TC_ENDBLOCKDATA`,
    annotationTooMany: (what, max) => `${what} has more than ${count(max)} content items`,
    resetAsValue: 'TC_RESET can only appear at a content boundary, not in place of a field value',
    blockDataAsValue: "blockdata isn't an object value; it can only appear in stream or annotation content",
    endBlockDataAsValue: "TC_ENDBLOCKDATA can't be used as an object value",
    unknownTypeCode: (code) => `unknown type code 0x${code}`,
    classDescNesting: (max) => `class descriptor nesting deeper than ${count(max)} levels`,
    handleNotClassDesc: (handle) => `handle 0x${handle} isn't a class descriptor`,
    handleIncompleteClassDesc: (handle) => `handle 0x${handle} points to an incomplete class descriptor`,
    unexpectedInClassDesc: (code) => `unexpected 0x${code} where a class descriptor should be`,
    nullClassDesc: {
      object: "an object's class descriptor can't be null",
      array: "an array's class descriptor can't be null",
      enum: "an enum's class descriptor can't be null",
      class: "a Class object's class descriptor can't be null",
    },
    negativeFieldCount: (cls, n) => `class ${cls} declares a negative field count ${n}`,
    badFieldTypeCode: (code) => `invalid field type code ${code}`,
    duplicateField: (cls, field) => `class ${cls} declares field ${field} more than once`,
    objectFieldsUnsorted: (cls) => `object fields of class ${cls} aren't sorted by name`,
    primitiveAfterObject: (cls) => `class ${cls} has primitive fields after object fields`,
    primitiveFieldsUnsorted: (cls) => `primitive fields of class ${cls} aren't sorted by name`,
    badObjectFieldDescriptor: (field, descriptor) => `object field ${field} has an invalid descriptor ${descriptor}`,
    badArrayFieldDescriptor: (field, descriptor) => `array field ${field} has an invalid descriptor ${descriptor}`,
    proxyInterfaceLimit: (n) => `proxy interface count ${n} exceeds 65,535`,
    unknownFlags: (cls, flags) => `class ${cls} has unknown classDescFlags 0x${flags}`,
    badFlagCombination: (cls, flags) => `class ${cls} has an invalid classDescFlags combination 0x${flags}`,
    serializableAndExternalizable: (cls) => `class ${cls} sets both SC_SERIALIZABLE and SC_EXTERNALIZABLE`,
    writeMethodWithoutSerializable: (cls) => `class ${cls} sets SC_WRITE_METHOD without SC_SERIALIZABLE`,
    blockDataWithoutExternalizable: (cls) => `class ${cls} sets SC_BLOCK_DATA without SC_EXTERNALIZABLE`,
    enumBadFlags: (cls) => `enum class ${cls} has an invalid flags combination`,
    enumHasFields: (cls) => `enum class ${cls} shouldn't declare serializable fields`,
    enumSuid: (cls) => `enum class ${cls} should have SUID 0`,
    externalizableHasFields: (cls) => `Externalizable class ${cls} shouldn't have a default field list`,
    noFlagsHasFields: (cls) => `class ${cls} has no serialization flags and shouldn't have a field list`,
    superclassCycle: 'the superclass chain of a class descriptor forms a cycle',
    superclassChainTooLong: (max) =>
      `the superclass chain of a class descriptor is deeper than ${count(max)} levels`,
    stringRef: {
      fieldType: (handle) => `handle 0x${handle} referenced as a field type isn't a completed String`,
      enumConstantName: (handle) =>
        `handle 0x${handle} referenced as an enum constant name isn't a completed String`,
    },
    stringExpected: {
      fieldType: (code) => `a field type should be a String or a String reference, found type code 0x${code}`,
      enumConstantName: (code) =>
        `an enum constant name should be a String or a String reference, found type code 0x${code}`,
    },
    proxySuperclass: 'the direct superclass descriptor of a dynamic proxy must be java.lang.reflect.Proxy',
    arrayAsObject: (cls) => `array type ${cls} must use TC_ARRAY, not TC_OBJECT`,
    leafWithoutFlags: (cls) => `the most-derived class ${cls} of TC_OBJECT has no usable serialization flags`,
    externalizableProtocol1: (cls) =>
      `Externalizable class ${cls} uses protocol 1, which has no end boundary a parser can find mechanically`,
    enumAsObject: (cls) => `enum class ${cls} must use TC_ENUM, not TC_OBJECT`,
    externalizableNotLeaf: (cls) =>
      `Externalizable class ${cls} isn't the most-derived class and can't be read as ordinary classdata`,
    chainWithoutFlags: (cls) =>
      `the TC_OBJECT classdata chain includes class ${cls}, which has no serialization flags`,
    tooManyLayouts: (cls, max) => `class ${cls} has more than ${count(max)} possible default-field layouts`,
    tooManyBoundaries: (cls, max) =>
      `class ${cls} has more than ${count(max)} possible defaultWriteObject insertion points`,
    noUniqueBoundary: (cls, cause) =>
      `no unique default-field boundary in the SC_WRITE_METHOD data of class ${cls}${cause ? `; ${cause}` : ''}`,
    ambiguousLayouts: (cls) =>
      `the possible default-field layouts of class ${cls} leave different cursor or handle states; refusing to guess`,
    unknownFieldTypeCode: (field, code) => `field ${field} has unknown type code ${code}`,
    arrayFlags: 'TC_ARRAY class descriptor flags should be SC_SERIALIZABLE only',
    arrayFieldsOrSuperclass: "a TC_ARRAY class descriptor can't have fields or a superclass",
    arrayNotArrayType: (cls) => `TC_ARRAY class descriptor ${cls} isn't an array type`,
    arrayNegativeLength: (cls, n) => `array ${cls} declares a negative length ${n}`,
    primitiveArrayInvalidLength: (cls, n) => `array ${cls} has an invalid length ${n}`,
    primitiveArrayOverflow: (cls, n) =>
      `array ${cls} declares ${count(n)} ${plural(n, 'item', 'items')}, more than the remaining bytes can hold`,
    badComponentDescriptor: (cls) => `array ${cls} has an invalid component descriptor`,
    enumWithoutFlag: (cls) => `TC_ENUM class descriptor ${cls} lacks SC_ENUM`,
    nestedException: "Java serialization: TC_EXCEPTION can't be nested inside another TC_EXCEPTION",
    exceptionNeedsThrowable: 'TC_EXCEPTION should be followed by a TC_OBJECT Throwable',
  },

  msgpack: {
    notMsgpack: (offset, message) => `Not MessagePack data (offset ${offset}): ${message}`,
    arrayOverflow: (n) =>
      `declares ${count(n)} ${plural(n, 'item', 'items')}, more than the remaining bytes can hold`,
    mapOverflow: (n) =>
      `declares ${count(n)} key-value ${plural(n, 'pair', 'pairs')}, more than the remaining bytes can hold`,
    neverUsed: '0xc1 is marked "never used" in the spec',
    unknownHeader: (hex) => `unknown header byte 0x${hex}`,
    intRange: 'integer outside the MessagePack int64 / uint64 range',
    float32Lossy: (value) => `${value} doesn't fit in float32; use float64 to keep its precision`,
    stringTooLong: (n) => `string too long: ${bytes(n)}`,
    binaryTooLong: (n) => `binary too long: ${bytes(n)}`,
    arrayTooLong: (n) => `array too long: ${count(n)} ${plural(n, 'item', 'items')}`,
    mapTooLong: (n) => `map too long: ${count(n)} ${plural(n, 'entry', 'entries')}`,
    extTypeRange: (code) => `ext type is a signed byte; ${code} doesn't fit`,
    extTooLong: (n) => `ext too long: ${bytes(n)}`,
    noPhpOrProtobuf: 'MessagePack has no PHP classes or protobuf fields',
    noTupleOrCall: 'MessagePack has no tuples or constructor calls',
    noJava: 'MessagePack has no Java classes, handles or blockdata',
  },

  php: {
    notPhp: (offset, message) => `Not PHP serialize data (offset ${offset}): ${message}`,
    expected: (token) => `expected ${token} here`,
    lengthTooLong: 'length exceeds the whole input',
    expectedLength: 'expected a length here',
    expectedInt: 'expected an integer here',
    intRange: 'integer outside the int64 range',
    notUtf8: {
      className: "class name isn't valid UTF-8",
      enumName: "enum name isn't valid UTF-8",
    },
    badEscape: '`\\` should be followed by two hex digits',
    floatTooLong: 'float literal too long',
    arrayKeyType: 'array keys must be integers or strings',
    boolDigit: 'a boolean must be 0 or 1',
    enumNoColon: 'enum name has no colon',
    refIndex: 'reference numbers start at 1',
    unknownToken: (token) => `unknown token \`${token}\``,
    keyType: 'PHP array keys must be integers or strings',
    refOrder:
      'R: / r: reference numbers depend on the traversal order at serialization time, so a rebuilt value would point at the wrong values',
    enumHasProperties: 'an enum has only a class name and a case name, no properties',
    customOpaque:
      "C: content is raw bytes written by the class itself; the format isn't self-describing, so there's no way to tell whether an edited value is still valid",
    intRangePhp: 'integer outside the PHP int64 range',
    noProtobufOrExt: 'PHP serialize has no protobuf fields or msgpack ext',
    noTupleOrCall: 'PHP serialize has no tuples or constructor calls',
    noJava: 'PHP serialize has no Java classes, handles or blockdata',
  },

  pickle: {
    notPickle: (offset, message) => `Not pickle data (offset ${offset}): ${message}`,
    nestingTooDeep: (max) => `Not pickle data: nesting deeper than ${count(max)} levels`,
    declaredBytesExceed: (declared, remaining) => `declares ${bytes(declared)}, but only ${remain(remaining)}`,
    label: {
      argument: (opcode) => `${opcode} argument`,
      moduleName: (opcode) => `${opcode} module name`,
      attributeName: (opcode) => `${opcode} attribute name`,
    },
    lineTooLong: (what) => `${what} is too long`,
    lineUnterminated: (what) => `${what} doesn't end with a newline`,
    stringUnquoted: 'STRING argument must be quoted',
    stringTrailingBackslash: 'STRING content ends with a lone backslash',
    badHexEscape: '`\\x` should be followed by two hex digits',
    badUnicodeEscape: (escape, width) => `\`\\${escape}\` should be followed by ${width} hex digits`,
    codePointRange: 'code point outside the Unicode range',
    stackEmptyPop: 'stack is empty, but this opcode needs to pop a value',
    popPastMark: 'this opcode popped past a MARK',
    stackEmptyPeek: 'stack is empty, but this opcode needs to read the top of the stack',
    missingMark: 'a MARK is needed here, but none precedes it',
    memoMissing: (index) => `memo has no entry ${index}`,
    appendTarget: (actual) => `APPEND target should be a list, found ${actual}`,
    setItemsUnpaired: "SETITEMS keys and values don't pair up",
    setItemTarget: (actual) => `SETITEM target should be a dict, found ${actual}`,
    addItemsTarget: (actual) => `ADDITEMS target should be a set, found ${actual}`,
    buildTarget: (actual) => `BUILD target should be an object, found ${actual}`,
    buildTwice: 'BUILD applied twice to the same object',
    notCallable: (actual) => `expected a callable here, found ${actual}`,
    expectedString: (what, actual) => `${what} should be a string, found ${actual}`,
    stopStack: (n) => `${count(n)} ${plural(n, 'value', 'values')} on the stack at STOP; expected exactly one`,
    stopTrailing: (n) => `${bytes(n)} left unparsed after STOP`,
    unknownProtocol: (version) => `unsupported protocol ${version}`,
    dictUnpaired: "DICT keys and values don't pair up",
    markLimit: (max) => `MARK nesting deeper than ${count(max)} levels`,
    argsNotTuple: (opcode, actual) => `${opcode} arguments should be a tuple, found ${actual}`,
    objWithoutClass: 'OBJ is missing its class',
    outOfBand:
      "protocol 5 out-of-band buffers keep data outside the byte stream and need a separate transport to read; Redis can't hold such a value",
    unknownOpcode: (hex) => `unknown opcode 0x${hex}`,
    badInt: (text, opcode) => `\`${text}\` isn't a valid ${opcode} integer`,
    badMemoIndex: (text) => `\`${text}\` isn't a memo index`,
  },

  protobuf: {
    notProtobuf: (offset, message) => `Not Protobuf data (offset ${offset}): ${message}`,
    varintOverflow: 'varint value exceeds 64 bits',
    varintTooLong: (max) => `varint longer than ${bytes(max)}`,
    groupUnterminated: (field) => `group of field #${field} has no end marker`,
    tagTooLarge: 'tag exceeds 32 bits; no field number is that large',
    strayEndGroup: (field) => `end-group marker for #${field} has no matching start marker`,
    groupMismatch: (opened, closed) => `group opened as #${opened}, but its end marker says #${closed}`,
    fieldNumberRange: (field, min, max) => `field number ${field} is outside ${min}..${max}`,
    lengthPrefixOverflow: (declared, left) => `length prefix says ${bytes(declared)}, but only ${remain(left)}`,
    undefinedWireType: (wire) => `undefined wire type ${wire}`,
    notInt: (field, wire, actual) => `field #${field} (${wire}) holds an integer, not ${actual}`,
    intRange: (field, wire, max) => `field #${field} (${wire}) must be within 0..${max}`,
    lenPayloadType: (actual) => `wire type 2 holds a nested message, string or bytes, not ${actual}`,
    notField: (actual) => `every item in a Protobuf message must be a field, found ${actual}`,
    groupType: (field, actual) => `field #${field} (group) holds a list of fields, not ${actual}`,
    loneWireType: (field, wire) => `wire type ${wire} of field #${field} can't appear on its own`,
    topLevel: (actual) => `the Protobuf top level is a message (an array of fields), not ${actual}`,
  },
}

export default codec
