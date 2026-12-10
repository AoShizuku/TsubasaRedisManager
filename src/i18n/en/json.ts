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
      "The server doesn't accept a path built from this field name, or some servers would silently read it as a different field (for example, leading or trailing whitespace, or a backslash), so it isn't read or written by path",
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
    query: 'Query',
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

  write: {
    menu: {
      edit: 'Edit value…',
      addField: 'Add field…',
      append: 'Append item…',
      insertBefore: 'Insert before…',
      insertAfter: 'Insert after…',
      remove: 'Delete',
    },
    title: {
      edit: 'Edit value',
      addField: 'Add field',
      insert: 'Insert item',
      append: 'Append item',
    },
    target: 'Location',
    name: 'Field name',
    value: 'Value',
    modeJson: 'JSON',
    modeString: 'String',
    hintJson:
      'Write JSON: strings in quotes; numbers, true, false, null, objects, and arrays as they are. Sent as written, without reformatting or converting numbers.',
    hintString: 'Type the string content itself, without quotes or escapes.',
    insertAt: (index) => `Inserted at index ${index}; items from there on move back by one`,
    appendAt: 'Appended to the end of the array',
    submit: {
      edit: 'Save',
      addField: 'Add',
      insert: 'Insert',
    },
    done: {
      edit: 'Saved',
      addField: 'Field added',
      insert: 'Item inserted',
    },
    loadingFull: 'Loading the full value…',
    tooLongToEdit: (total) => `This string is ${total}, over the limit that can be loaded, so it can't be edited here`,
    binaryString: "This string isn't UTF-8, so it can't be edited in a text box",
    containerEdit: 'Edit objects and arrays with "Edit as text"',
    unaddressable: "The server can't address this field by path; edit it in the parent's text instead",
    keyGone:
      "This key no longer exists or is no longer JSON, so nothing was written. Copy your input first, then check the key again.",
    copyInput: 'Copy input',
    inputCopied: 'Input copied',
    unaddressableName:
      "This field name can't be added by path: the server doesn't accept a path built from it, or some servers would write it somewhere else (for example, leading or trailing whitespace, a backslash, / or ~). You can add it in this object's text instead.",
    editInContainer: "Edit in this object's text…",
    targetGone: (reason) => `${reason}. The node it belongs to was loaded again.`,
    removeTitle: 'Delete node?',
    removeGuarded:
      "The selection just moved back to the parent, so Delete won't delete it too. To delete it, move the selection first, or use the context menu.",
    addedHidden: (name) => `Field ${name} was added, but it isn't in the list shown right now`,
    crString:
      "This string contains carriage returns (\\r), which the text box would turn into line breaks and lose on save. Switched to JSON, where they're written as \\r.",
    crPasted:
      "The pasted text contained carriage returns (\\r), which the text box turned into line breaks. To keep them, use JSON and write them as \\r.",
  },

  query: {
    placeholder: 'JSONPath, e.g. $..price',
    run: 'Run',
    useSelection: 'Use selected path',
    useSelectionTitle: 'Fill in the path of the node selected in the tree; you can keep editing it',
    menu: 'Query from this path…',
    hint: 'Type a JSONPath and press Enter. The path is sent to the server as typed: paths starting with $ return an array of all matches, legacy paths (like .a) return the value itself.',
    readonlyNote:
      "Query results are read-only: the server doesn't return the path of each match, so results can't be mapped back to nodes in the tree.",
    result: 'Result',
    failed: 'Query failed',
    pathFailed: "Couldn't get the path",
    truncated: (shown, total) =>
      `The result is too large; only the first ${shown} of ${total} was fetched. Truncated JSON isn't valid JSON, so it isn't formatted.`,
    binary: "The result has strings that aren't UTF-8; they're shown as �.",
    stale: 'This result was fetched before the document changed; run the query again to see the latest.',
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
      "This field can't be addressed by path (the server rejects the path, or some servers would read the name as a different field), so its value can't be read",
  },
}

export default json
