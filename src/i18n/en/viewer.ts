import type { Messages } from '../types'
import { count, plural } from '../helpers'

const viewer: Messages['viewer'] = {
  reading: 'Loading…',
  addFailed: 'Add failed',
  valueDetails: 'Value details',
  addMember: 'Add member',
  deleteMember: 'Delete member?',
  memberDetails: 'Member details',
  memberNoTarget:
    "Set members have no separate locator, so the full value can't be re-fetched — the member is the value itself, and pinpointing it takes the full member.",
  structTag: 'Structure',
  truncatedTag: 'Truncated',
  field: 'Field',
  value: 'Value',
  member: 'Member',
  score: 'Score',

  type: {
    unknown: 'Unknown',
    size: {
      string: (n) => `{b}${count(n)}{/b} ${plural(n, 'byte', 'bytes')}`,
      hash: (n) => `{b}${count(n)}{/b} ${plural(n, 'field', 'fields')}`,
      list: (n) => `{b}${count(n)}{/b} ${plural(n, 'element', 'elements')}`,
      set: (n) => `{b}${count(n)}{/b} ${plural(n, 'member', 'members')}`,
      zset: (n) => `{b}${count(n)}{/b} ${plural(n, 'member', 'members')}`,
      stream: (n) => `{b}${count(n)}{/b} ${plural(n, 'entry', 'entries')}`,
      json: {
        object: (n) => `{b}${count(n)}{/b} ${plural(n, 'field', 'fields')}`,
        array: (n) => `{b}${count(n)}{/b} ${plural(n, 'item', 'items')}`,
        string: (n) => `{b}${count(n)}{/b} ${plural(n, 'byte', 'bytes')}`,
      },
      unknown: (n) => `{b}${count(n)}{/b} ${plural(n, 'item', 'items')}`,
    },
  },

  key: {
    vanishedTitle: 'This key no longer exists',
    vanishedBody: 'It may have expired or been deleted by another client.',
    recheck: 'Check again',
    closeTab: 'Close tab',
    renamePlaceholder: 'New key name (text)',
    encoding: 'encoding',
    rename: 'Rename',
    moreActions: 'More actions',
    unknownType: 'Unknown type',
    copiedBase64: 'Copied as Base64',
    copiedName: 'Key name copied',
    renamed: 'Renamed',
    renameFailed: 'Rename failed',
  },

  toolbar: {
    search: 'Search',
    loaded: (n) => `${count(n)} loaded`,
    loadedOf: (n, total) => `${count(n)} of ${count(total)} loaded`,
  },

  string: {
    plainText: 'Plain text',
    bitmap: 'Bitmap',
    bitmapCodecBlocked: "Bitmap mode reads the server's raw bytes; codecs don't apply",
    bitmapDirty: 'The editor has unsaved changes: save them, or refresh to discard them, before switching to bitmap',
    bitmapTitle: "Show the value's raw bytes as a bit grid to view and edit bit by bit",
    format: 'Format',
    formatJson: 'Format JSON',
    formatInBitmap: 'Not available in bitmap mode',
    bitmapNoSave: 'Writes bit by bit; nothing to save',
    savedReencoded: (chain) => `Re-encoded with ${chain} and saved`,
    keepTtlBlocked: (keepTtl, scripting) => `${keepTtl}; ${scripting}`,
    saveBlocked: (reason) => `"Save" is unavailable: ${reason}`,
    truncatedTitle: "The value is truncated; saving would drop the part that isn't shown",
    binaryTitle: "This layer isn't UTF-8; the editor shows it as hex",
    reencodeTitle: (chain) => `Saving re-encodes with ${chain} before writing back`,
    structReadonly: (reason) => `${reason} The editor is now read-only.`,
    truncatedBanner: (shown, total) =>
      `This value is too large; only the first ${shown} of ${total} is shown. The editor is now read-only so that saving can't drop the rest.`,
    binaryLayerBanner:
      'The decoded layer isn\'t valid UTF-8, so it\'s shown above as hex. Saving that hex would write the hex text itself as the value, so the editor is now read-only — apply another codec, switch to "Bitmap" to edit bit by bit, or write it from the CLI.',
    binaryValueBanner:
      'This value isn\'t valid UTF-8, so it\'s shown above as hex. Saving that hex would write the hex text itself as the value, so the editor is now read-only — apply a codec, switch to "Bitmap" to edit bit by bit, or write it from the CLI.',
    moreLines: (n) => `${count(n)} more ${plural(n, 'line', 'lines')} will appear once the editor is ready`,
  },

  hash: {
    ttlColumn: 'TTL',
    searchPlaceholder: 'Search field names',
    add: 'Add field',
    edit: 'Edit field',
    deleteTitle: 'Delete field?',
    fieldTtlFailed: 'Failed to set field TTL; some fields may already have changed',
    drawerTitle: (field) => `Field ${field}`,
    drawerTitleRemaining: (field, ttl) => `Field ${field} · ${ttl} left`,
    drawerTitleTtl: (field, state) => `Field ${field} · ${state}`,
    binaryFieldName: "The field name isn't UTF-8; the edit box shows it as hex",
    editHint: 'Decode it in the value details first, or edit it from a CLI tab.',
    keepTtlNote: "Saving keeps the field's existing TTL; a renamed field keeps the original expiry time.",
    selected: (n) => `{b}${count(n)}{/b} selected`,
    loadedOnly: (n) => `of ${count(n)} loaded`,
    setTtl: 'Set TTL…',
  },

  list: {
    append: 'Append',
    appendTail: 'Append to tail',
    insertHead: 'Insert at head',
    insertFailed: 'Insert failed',
    item: (index) => `Item ${index}`,
    editItem: (index) => `Edit item ${index}`,
    editHint: 'Load the full value or decode it in the value details; to edit, use a CLI tab.',
    deleteTitle: 'Delete this item?',
    deleteBlocked: (reason) => `"Delete" is unavailable: ${reason}`,
    gone: 'That position no longer exists; the list may have just been changed elsewhere',
  },

  set: {
    searchPlaceholder: 'Search members',
  },

  zset: {
    editScore: 'Edit score',
    editMember: 'Edit member',
    invalidScore: 'The score must be a number, or inf / -inf',
  },

  drawer: {
    expand: 'Expand',
    collapse: 'Collapse',
    selectRow: 'Select a row to see the full value',
    truncated: (shown, total) => `This value is too large; only the first ${shown} of ${total} was fetched.`,
    omitted: (total) => `This value is ${total}, over the limit for values read with the list, so it wasn't fetched.`,
    needFullBytes: 'Compressed and serialized formats need the full bytes to decode.',
    noTarget: 'This value has no locator to re-fetch it with.',
    loadFull: 'Load full value',
    loadFullFailed: 'Failed to load the full value',
    lossy: (reason) =>
      `The decoded structure can't be encoded back to the original bytes (${reason}), so what's shown below is lossy.`,
    stillTruncated: 'The value is over 8 MB; what came back is still truncated',
    fullLoaded: 'Full value loaded',
    previewTruncated: 'Value too large; only the beginning was fetched',
  },

  codec: {
    button: 'Codec',
    detect: 'Auto-detect',
    caption: 'Codecs',
    notImplemented: 'Not implemented',
    decoded: (chain) => `Decoded as ${chain}`,
    decodeFailed: (codec) => `Failed to decode as ${codec}`,
    noneDetected: 'No supported codec detected',
    detectFailed: 'Auto-detect failed',
    undo: (codec) => `Undo ${codec}`,
    reset: 'Restore original value',
  },

  codecs: {
    javaSerialize: 'Java serialization',
    roundTrip: 'Decode and encode',
    decodeOnly: 'Decode only',
    unsupported: 'Not supported yet',
  },
}

export default viewer
