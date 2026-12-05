import type { Messages } from '../types'
import { count, plural } from '../helpers'

const hll: Messages['hll'] = {
  add: 'Add',
  addPlaceholder: 'Add element, Enter to submit · PFADD',
  addUnavailable: 'PFADD unavailable',
  addBlockedCorrupted: "This value failed HyperLogLog validation, so elements can't be added",
  added: 'Added; cardinality changed',
  addedUnchanged: 'Added; cardinality unchanged (the element may already be counted)',
  addFailed: 'Add failed',
  validationFailed: 'Validation failed',
  readdHint: "Re-adding a counted element doesn't change the count",

  estimated: 'Estimated cardinality',
  stdError: 'Standard error ±0.81%',
  approx: (n) => `about ±${count(n)}`,
  note:
    "HyperLogLog estimates distinct counts with 16,384 probabilistic registers and {b}doesn't store the elements themselves{/b} — counted members can't be listed, searched, or removed, so there's no member table here. To merge HLLs, use {code}PFMERGE{/code} in the CLI.",
  rejectedTitle: 'The server refused to count this as a HyperLogLog',
  rejectedBody:
    "The header has the HYLL magic number, but the data failed the server's validation — another client may have truncated or rewritten this value. Shown below as raw bytes, read-only.",

  structTitle: 'Structure and raw bytes',
  structLoadFailed: 'Failed to load the structure',
  viewParsed: 'Parsed',
  viewRaw: 'Raw',
  header: 'Header · 16 B',
  magic: 'Magic',
  denseDesc: '· fixed-length register array',
  sparseDesc: '· variable-length opcode stream',
  reserved: 'Reserved',
  allZero: 'All zero ✓',
  cachedCard: 'Cardinality cache',
  u64le: 'u64 little-endian =',
  staleBit: 'Stale bit (MSB) =',
  cacheStale: '1 · cache stale',
  cacheValid: '0 · cache valid',
  registerLength: 'Register area length',
  expected: (size) => `expected ${size}`,
  headerInvalid: 'The header failed validation — this may not be a HyperLogLog; see the raw bytes.',
  registerArea: 'Register area',
  sparseRegion: (size, registers) => `${size} opcode stream · expands to ${count(registers)} registers`,
  missingRegisters: (n) => `${count(n)} ${plural(n, 'register', 'registers')} missing`,
  nonzero: 'Non-zero registers',
  max: 'Max',
  mean: 'Mean',
  brightness: 'Brightness = register value; 0 is black',
  lowFillHint:
    'Cardinality is far below the register count, so mostly black is normal; bright dots are registers that were hit and should be evenly scattered',
  healthHint: 'Even noise means healthy; large solid blocks or stripes are what corruption looks like',
  hatched: (n) => `Hatched band = ${count(n)} ${plural(n, 'register', 'registers')} lost to truncation`,
  byteN: (index) => `Byte ${index}`,
  // 列宽 42px，放不下 "Register 0"
  registerN: (index) => `Reg ${index}`,
  packing: 'Every 3 bytes hold 4 registers, and the boundaries line up only every 24 bits — hex is inherently unreadable here',
  unexpandable: "The registers can't be expanded (corrupt sparse opcodes or a bad length); see the raw bytes.",
  rawMore: (rest, total) => `… ${rest} more not shown (${total} total)`,

  rawShown: (shown, total) => `Showing the first ${shown} of ${total}`,
  noSave: "The viewer doesn't save — to rewrite raw bytes, use the CLI (GET / SET)",
  pfcountNote: 'PFCOUNT · runs on open and refresh',
  cacheNote:
    "Counting refreshes the 8-byte cardinality cache in the header on the server: the physical bytes may change, the logical value doesn't",
  readonlyTag: "Read-only session: can count, can't add",
}

export default hll
