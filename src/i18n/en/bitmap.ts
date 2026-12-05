import type { Messages } from '../types'
import { count, plural } from '../helpers'

const bitmap: Messages['bitmap'] = {
  jumpPlaceholder: 'Jump to bit offset, Enter',
  findAfter: 'Search after the selected bit',
  nextBit: (bit) => `Next ${bit}`,
  perRow: 'Per row',
  cellsTitle: 'Cells show 0 / 1 digits; good for reading small values bit by bit',
  blocksTitle: 'Color blocks only; good for spotting distribution and "everything shifted by one"',
  totalSize: (bytes, bits) => `Total ${count(bytes)} B · ${count(bits)} ${plural(bits, 'bit', 'bits')}`,
  ones: (ones, bits) => `Set bits {b}${count(ones)}{/b} / ${count(bits)}`,
  prevWindow: 'Previous window',
  nextWindow: 'Next window',
  windowRange: (index, total, from, to) => `Window ${count(index)} / ${count(total)} · bytes ${count(from)}–${count(to)}`,
  windowOnes: (ones, bits) => `This window {b}${count(ones)}{/b} / ${count(bits)}`,
  full: (ones) => `Total {b}${count(ones)}{/b}`,
  fullChunked: (ones) => `Total {b}${count(ones)}{/b} (chunked)`,
  fullIncomplete: (ones) => `Total {b}${count(ones)}{/b} (incomplete)`,
  chunkProgress: (done) => `Counting chunks: ${count(done)}`,
  chunkProgressOf: (done, total) => `Counting chunks: ${count(done)} / ${count(total)}`,
  countAll: 'Full count',
  countChunkedTitle: 'Count the whole value in 1 MiB chunks; cancellable',
  countSingleTitle: 'Run BITCOUNT on the whole value, O(N)',

  empty: 'The value is empty; there are no bits to show.',
  byte: 'byte',
  index: 'index',
  mask: 'mask',
  value: 'value',
  currentValue: 'current value',
  sameAs: 'same as',
  setTo: (bit) => `Set to ${bit}`,

  outsideValue: (size, maxOffset, offset, extended) =>
    `Currently ${size} (max offset ${maxOffset}). Offset ${count(offset)} is outside the value; writing it zero-pads the value to {b}${extended}{/b}`,
  extendAndSet: 'Extend and set to 1',
  resumeFind: 'Keep searching',
  readonlyTag: "Read-only session: can view, can't write",
  readonlyTitle: "Read-only session: can view and search, can't write",
  hints: 'Click to select · arrow keys to move · Space to flip',
  perWindow: 'Per window',

  was: (bit) => `→ was ${bit}`,
  wasMismatch: (bit) =>
    `→ was ${bit}, not what was shown: this bit was changed elsewhere, so the current window was reloaded`,
  written: 'Written',
  undo: 'Undo',
  writeFailed: 'Write failed',
  undone: 'Undone',
  undoFailed: 'Undo failed',
  jumped: (offset, byte) => `Jumped to offset ${count(offset)} (byte ${count(byte)})`,
  extendTitle: (size) => `Extend the value to ${size}?`,
  extendBody: (offset, current, next) =>
    `Offset ${count(offset)} is outside the current value (${current}). SETBIT will zero-pad the value to ${next}: the server allocates that much memory at once and blocks other commands while it runs. After extending, undo can only clear this bit; it can't shrink the value back.`,
  extendConfirm: 'Extend and write',
  extendedNote: (from, to) => `→ value extended from ${from} to ${to}`,
  extended: (size) => `Extended to ${size}; extending can't be undone`,
  cancelled: 'Cancelled',
  foundLocally: (bit) => `Next ${bit} is in the current window: found locally, no command sent`,
  atEnd: (bit) => `Reached the end of the value; no ${bit} after this point`,
  searching: (fromByte) => `Searching from byte ${count(fromByte)}…`,
  found: (bit, offset, byte) => `→ next ${bit} at offset ${count(offset)} (byte ${count(byte)})`,
  notWithinLimit: (bit, lastByte) => `→ no ${bit} in the next 16 MiB (searched up to byte ${count(lastByte)})`,
  noneAfter: (bit) => `→ no ${bit} after this point`,
  countCancelled: 'Full count cancelled',
  countFailed: 'Full count failed',
  chunkedIncomplete: (failed) =>
    `Chunked count finished, but ${count(failed)} ${plural(failed, 'chunk', 'chunks')} failed; the result is incomplete`,
  chunkedDone: (chunks) => `Chunked count finished: ${count(chunks)} ${plural(chunks, 'chunk', 'chunks')} of 1 MiB`,
  singleWindow: (size) => `The value is only ${size}, so it all fits in one window`,

  offsetNotInteger: 'Enter a non-negative integer offset',
  offsetTooLarge: (max) => `Exceeds the SETBIT limit: the max offset is ${count(max)}`,
}

export default bitmap
