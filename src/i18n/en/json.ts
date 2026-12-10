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
