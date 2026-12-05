import type { Messages } from '../types'
import { count, plural } from '../helpers'

const browser: Messages['browser'] = {
  columns: {
    type: 'Type',
    memory: 'Memory',
    encoding: 'Encoding',
  },
  newKey: 'New key',
  patternPlaceholder: 'MATCH pattern, e.g. cache:page:*',
  scan: 'Scan',
  scanning: 'Scanning…',
  scanFailed: 'Scan failed',
  analysisMode: 'Analysis mode',
  analysisCost: 'One extra query per key',
  keyCount: (n, complete) =>
    `${count(n)}${complete ? '' : '+'} ${complete ? plural(n, 'key', 'keys') : 'keys'}`,
  analyzing: (done, total) => `Analyzing ${count(done)} / ${count(total)}`,
  memoryUnavailable:
    'This server didn\'t return {code}MEMORY USAGE{/code}, so the memory column is empty — usually because of an ACL restriction or {code}rename-command{/code}. For memory data, use "Memory analysis" in the tab bar, which runs as a backend task.',
  empty: 'No keys match the current filter',
  menu: {
    cloneKey: 'Clone key…',
    newKey: 'New key…',
  },
  selection: {
    count: (n) => `{b}${count(n)}{/b} ${plural(n, 'key', 'keys')} selected`,
    scope: (rows) => `Only the ${count(rows)} loaded ${plural(rows, 'row', 'rows')}`,
    export: 'Export…',
    setTtl: 'Set TTL…',
    delete: 'Delete…',
  },
  readonlyHint: 'This connection is read-only',
  sortScope: (loaded, complete) =>
    `Sorting covers only the {b}${count(loaded)}{/b} loaded ${plural(loaded, 'key', 'keys')}${complete ? '' : '; scan incomplete'}`,
}

export default browser
