import type { Messages } from '../types'
import { count, plural } from '../helpers'

const json: Messages['json'] = {
  root: 'Root',
  emptyName: '(empty name)',
  size: {
    fields: (n) => `${count(n)} ${plural(n, 'field', 'fields')}`,
    items: (n) => `${count(n)} ${plural(n, 'item', 'items')}`,
  },
  notFetched: 'Too large, not loaded',

  state: {
    missing: 'Gone',
    missingTitle: 'This node was deleted elsewhere after it was expanded',
    stale: 'Out of date',
    staleTitle:
      "This node was changed elsewhere while it was being read, so the mismatched value isn't shown. Refresh to read it again.",
    unaddressable: "Can't be addressed by path",
    unaddressableTitle:
      "The server doesn't accept a path built from this field name, or the name starts or ends with whitespace (some servers silently trim it into a different name), so it can't be read on its own",
  },

  copyPath: 'Copy path',
  pathCopied: 'Path copied',
  refreshNode: 'Refresh this node',
  refreshFailed: 'Failed to refresh the node',
  loadFailed: 'Failed to load JSON',
  reload: 'Load again',

  wide: {
    summary: (n) => `${count(n)} ${plural(n, 'field', 'fields')}, over the default limit; the field list wasn't loaded`,
    forceList: 'List anyway',
    forceFailed: 'Failed to list the fields',
    openByName: 'Open by name…',
  },
  openByName: {
    title: 'Open field by name',
    label: 'Field name',
    missing: (name) => `There's no field named ${name}`,
    failed: 'Failed to open the field',
  },

  filter: {
    placeholder: (n) => `Filter ${count(n)} field ${plural(n, 'name', 'names')}`,
    matched: (n, total) => `${count(n)} of ${count(total)} match`,
  },

  view: {
    text: 'Text',
    tree: 'Tree',
    textBlocked: (memory, limit) =>
      `The document is about ${memory}, over the ${limit} limit for opening as text; browse it in the tree instead`,
    textUnavailable: (reason) => `"Text" is unavailable: ${reason}`,
  },

  text: {
    saveRootTitle: "Write back the whole document, keeping the key's TTL",
    binaryTitle: "The document has strings that aren't UTF-8, so this text can't be saved",
    binaryBanner:
      "The document has strings that aren't UTF-8; they're shown as �. Saving this text would change them, so it's read-only. Edit individual nodes in the tree instead.",
    staleDraft:
      'This document was just changed in the tree, and the draft in the editor is based on the earlier content: saving overwrites the whole document with it.',
    discardTitle: 'Discard unsaved changes?',
    discardBody: "The changes in the editor haven't been saved; loading again discards them.",
    discard: 'Discard changes',
    keyMissing: (name) => `Field ${name} wasn't found in the text`,
    keyGone:
      "This key no longer exists or is no longer JSON, so the changes weren't saved. Copy the draft first, then check the key again.",
    copyDraft: 'Copy draft',
    draftCopied: 'Draft copied',
    recheckKey: 'Check key again',
    openTree: 'Browse in tree',
  },

  edit: {
    menu: 'Edit as text…',
    menuReadonly: 'View as text…',
    inParent: "Edit in parent's text…",
    inParentReadonly: "View in parent's text…",
    title: 'Edit as text',
    titleReadonly: 'View as text',
    checking: 'Checking the size…',
    blocked: (memory, limit) =>
      `This node is about ${memory}, over the ${limit} limit for opening as text; browse it node by node in the tree instead`,
    unreachable:
      "This field's name can't be turned into a path, and its parent is over the limit for opening as text: it can't be reached on this server.",
    note: "Writes only this node; the key's TTL stays as it is.",
    discardBody: "The changes in the editor haven't been saved; closing the dialog discards them.",
  },

  drawer: {
    root: 'Root',
    field: (name) => `Field ${name}`,
    item: (index) => `Item ${index}`,
    select: 'Select a node to see its value',
    container: 'Expand objects and arrays in the tree',
    pending: 'Loading this node…',
    missing: 'This node no longer exists',
    stale: 'This node is out of date; refresh it first',
    unaddressable:
      "This field can't be addressed by path (the server rejects the path, or the name starts or ends with whitespace), so its value can't be read",
  },
}

export default json
