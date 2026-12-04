import { describe, expect, it } from 'vitest'
import {
  ancestorPaths,
  buildKeyTree,
  flattenTree,
  isPrefixCovered,
  matchPatternFor,
  scopedSearchPattern,
  searchBoxBrowserPattern,
  type LoadedKey,
} from './keyTree'
import { keyId, keyIdText, textKeyId, type KeyId } from './redisKey'
import { base64FromBytes } from './redisText'

function entry(key: string): LoadedKey {
  return { key: textKeyId(key), keyType: 'string', ttl: null }
}

describe('matchPatternFor', () => {
  it('前缀加分隔符再加星号', () => {
    expect(matchPatternFor('cache:page', ':')).toBe('cache:page:*')
  })

  it('空前缀是整个 DB', () => {
    expect(matchPatternFor('', ':')).toBe('*')
  })

  it('分隔符为空时退化成前缀匹配', () => {
    expect(matchPatternFor('cache', '')).toBe('cache*')
  })

  /*
   * 这一组是批量删除的安全前提，不是锦上添花。
   *
   * 不转义时 `evil[ab]:*` 里的 `[ab]` 是字符类：匹配不到用户右键的那一片，
   * 反而命中 `evila:1`。右键 → 批量删除会因此删掉一个无关的 key。
   */
  describe('glob 元字符必须转义', () => {
    it('方括号不再是字符类', () => {
      expect(matchPatternFor('evil[ab]', ':')).toBe('evil\\[ab\\]:*')
    })

    it('前缀里的星号与问号只代表它们自己', () => {
      expect(matchPatternFor('a*b', ':')).toBe('a\\*b:*')
      expect(matchPatternFor('v?', ':')).toBe('v\\?:*')
    })

    it('反斜杠自己也要转义，否则会吃掉后面那个字符', () => {
      expect(matchPatternFor('a\\b', ':')).toBe('a\\\\b:*')
    })

    it('分隔符同样要过一遍 —— 它也可能是元字符', () => {
      expect(matchPatternFor('cache', '?')).toBe('cache\\?*')
    })

    it('末尾的星号是我们自己加的，不受转义影响', () => {
      expect(matchPatternFor('cache:page', ':').endsWith(':*')).toBe(true)
    })
  })

  /*
   * 转义之后模式的语义**就是**「以这个字面前缀开头」。删完裁树时
   * 前端一个 startsWith 就精确等价，不必再实现一份 glob 匹配器。
   */
  it('右键拿到的段落路径就是字面前缀，与模式同义', () => {
    const tree = buildKeyTree([entry('evil[ab]:1'), entry('evila:1')], ':')
    const rows = flattenTree(tree, { expanded: new Set(), compact: true, separator: ':' })
    // 紧凑合并把 `evil[ab]` 与它唯一的孩子并成一行，中间段只在右键时才有身份 ——
    // 菜单拿的是 segments[i].path，与这里取的是同一个东西
    const segment = rows
      .flatMap((row) => row.segments)
      .find((item) => item.path === 'evil[ab]')

    expect(segment).toBeDefined()
    expect(matchPatternFor(segment!.path, ':')).toBe('evil\\[ab\\]:*')
    expect('evil[ab]:1'.startsWith(`${segment!.path}:`)).toBe(true)
    expect('evila:1'.startsWith(`${segment!.path}:`)).toBe(false)
  })
})

/*
 * 「在此搜索」的模式拼装（doc/frontend/key-tree.md「文件夹内搜索与前缀权威」）。两个既有决策在这里汇合，缺一不可：
 * 前缀来自树、是字面路径，必须转义；用户词是 glob，**不转义** ——
 * 同一个词在全局搜索框与前缀作用域下语义分裂，比元字符伤到新手更糟。
 */
describe('scopedSearchPattern', () => {
  it('前缀 + 分隔符在前，包裹后的词在后', () => {
    expect(scopedSearchPattern('user', ':', 'foo')).toBe('user:*foo*')
  })

  it('词里已有 * 就原样使用，与全局搜索同一条包裹规则', () => {
    expect(scopedSearchPattern('user', ':', 'foo*')).toBe('user:foo*')
  })

  it('词为空即「扫描此前缀」，与 matchPatternFor 完全一致', () => {
    expect(scopedSearchPattern('user', ':', '')).toBe(matchPatternFor('user', ':'))
    expect(scopedSearchPattern('user', ':', '   ')).toBe('user:*')
  })

  it('前缀里的元字符转义，词里的不转义', () => {
    expect(scopedSearchPattern('evil[ab]', ':', 'v?')).toBe('evil\\[ab\\]:*v?*')
    expect(scopedSearchPattern('a*b', ':', 'x[1]')).toBe('a\\*b:*x[1]*')
  })

  it('分隔符与前缀同属字面部分，一样要转义', () => {
    expect(scopedSearchPattern('cache', '?', 'x')).toBe('cache\\?*x*')
  })

  it('无前缀时退化成全局搜索的包裹规则', () => {
    expect(scopedSearchPattern('', ':', 'foo')).toBe('*foo*')
    expect(scopedSearchPattern('', ':', 'fo*o')).toBe('fo*o')
  })
})

/*
 * 搜索框「在 Key 浏览器中查看」的模式按输入框此刻的内容重算，不读 Session.pattern：
 * 防抖窗口里后者还是旧词的模式（doc/frontend/tabs.md「上下文入口：从树里带着上下文进去」）。
 */
describe('searchBoxBrowserPattern', () => {
  it('与搜索本身同一套拼法：全局搜索包 *词*，含 * 原样', () => {
    expect(searchBoxBrowserPattern(null, ':', 'order')).toBe('*order*')
    expect(searchBoxBrowserPattern(null, ':', 'order:*')).toBe('order:*')
    expect(searchBoxBrowserPattern(null, ':', '  order ')).toBe(scopedSearchPattern('', ':', '  order '))
  })

  it('带前缀作用域：前缀与分隔符转义，词不转义', () => {
    expect(searchBoxBrowserPattern('evil[ab]', ':', 'v?')).toBe('evil\\[ab\\]:*v?*')
  })

  it('作用域下词为空就是这个前缀本身', () => {
    expect(searchBoxBrowserPattern('user', ':', '')).toBe('user:*')
    expect(searchBoxBrowserPattern('user', ':', '  ')).toBe(matchPatternFor('user', ':'))
  })

  it('词空且无作用域 = 没有搜索可带走，不退化成 *', () => {
    expect(searchBoxBrowserPattern(null, ':', '')).toBeNull()
    expect(searchBoxBrowserPattern(null, ':', '   ')).toBeNull()
  })
})

/*
 * 前缀权威集的包含关系（doc/frontend/key-tree.md「前缀权威」）。集合按完整前缀存（不是行索引），
 * 判定必须对子前缀成立：`user` 扫到底了，`user:profile` 是它子树的子树。
 */
describe('isPrefixCovered', () => {
  const set = new Set(['user', 'evil[ab]'])

  it('前缀本身在集合里', () => {
    expect(isPrefixCovered(set, 'user', ':')).toBe(true)
  })

  it('子前缀与更深的子孙都被覆盖', () => {
    expect(isPrefixCovered(set, 'user:profile', ':')).toBe(true)
    expect(isPrefixCovered(set, 'user:profile:1001', ':')).toBe(true)
  })

  it('只认整段边界：user 不覆盖 userx', () => {
    expect(isPrefixCovered(set, 'userx', ':')).toBe(false)
    expect(isPrefixCovered(set, 'userx:1', ':')).toBe(false)
  })

  it('祖先不因子孙权威而权威 —— 方向不能反', () => {
    expect(isPrefixCovered(new Set(['user:profile']), 'user', ':')).toBe(false)
  })

  it('集合里的前缀按字面比较，元字符没有特殊含义', () => {
    expect(isPrefixCovered(set, 'evil[ab]:1', ':')).toBe(true)
    expect(isPrefixCovered(set, 'evila:1', ':')).toBe(false)
  })

  it('空集合、空路径都不覆盖', () => {
    expect(isPrefixCovered(new Set<string>(), 'user:1', ':')).toBe(false)
    expect(isPrefixCovered(set, '', ':')).toBe(false)
  })

  it('空分隔符（列表模式）只认完全相等', () => {
    expect(isPrefixCovered(new Set(['user']), 'user', '')).toBe(true)
    expect(isPrefixCovered(new Set(['user']), 'user:1', '')).toBe(false)
  })

  it('多字符分隔符按整串剥段', () => {
    expect(isPrefixCovered(new Set(['a']), 'a::b::c', '::')).toBe(true)
    expect(isPrefixCovered(new Set(['a:']), 'a::b', '::')).toBe(false)
  })
})

function binaryEntry(...bytes: number[]): LoadedKey {
  const key = keyId({ text: null, base64: base64FromBytes(new Uint8Array(bytes)), totalBytes: null })
  return { key, keyType: 'string', ttl: null }
}

function ascii(text: string): number[] {
  return Array.from(new TextEncoder().encode(text))
}

function rowsOf(entries: LoadedKey[], expanded: string[] = []) {
  const tree = buildKeyTree(entries, ':')
  return flattenTree(tree, { expanded: new Set(expanded), compact: false, separator: ':' })
}

describe('二进制 key 的切段', () => {
  it('从第一个非法段起整体成为叶子，落在文本文件夹下', () => {
    const leaf = binaryEntry(...ascii('user:'), 0xff, 0xfe, ...ascii(':1'))
    const rows = rowsOf([leaf, entry('user:2')], ['user'])
    expect(rows.map((row) => [row.depth, row.segments[0].text, row.kind, row.binary])).toEqual([
      [0, 'user', 'ns', false],
      [1, '\\xff\\xfe:1', 'key', true],
      [1, '2', 'key', false],
    ])
    // 叶子的 path 是 key 的身份，打开、选中、标灰都用它
    expect(rows[1].path).toBe(leaf.key)
  })

  it('前缀本身是二进制的 key 落在根上', () => {
    const rows = rowsOf([binaryEntry(0xff, 0xfe, ...ascii(':bin'))])
    expect(rows).toHaveLength(1)
    expect(rows[0]).toMatchObject({ depth: 0, kind: 'key', binary: true, hasChildren: false })
    expect(rows[0].segments[0].text).toBe('\\xff\\xfe:bin')
  })

  it('文件夹的 path 走同一个转义，解得出文本前缀', () => {
    const rows = rowsOf([entry('\0lead:x')], [textKeyId('\0lead')])
    expect(rows[0].path).toBe('\0t\0lead')
    expect(keyIdText(rows[0].path)).toBe('\0lead')
    expect(rows[1].path).toBe(textKeyId('\0lead:x'))
  })

  it('以 \\0b 开头的文本文件夹撞不上二进制 key', () => {
    const binary = binaryEntry(0xff)
    const lookalike = entry(`${binary.key}:child`)
    const rows = rowsOf([binary, lookalike], [textKeyId(binary.key)])
    const paths = rows.map((row) => row.path)
    expect(new Set(paths).size).toBe(paths.length)
    expect(rows.find((row) => row.binary)?.path).toBe(binary.key)
  })

  it('既是 key 又是前缀的文本节点只有一个', () => {
    const rows = rowsOf([entry('user'), entry('user:1')])
    expect(rows).toHaveLength(1)
    expect(rows[0]).toMatchObject({ kind: 'key', hasChildren: true })
  })

  it('ancestorPaths 只给文本文件夹', () => {
    expect(ancestorPaths(binaryEntry(...ascii('a:b:'), 0xff).key, ':')).toEqual(['a', 'a:b'])
    expect(ancestorPaths(textKeyId('a:b:c'), ':')).toEqual(['a', 'a:b'] as KeyId[])
  })

  it('空分隔符下不切段，二进制 key 整体是根上的叶子', () => {
    const leaf = binaryEntry(...ascii('a:'), 0xff)
    const rows = flattenTree(buildKeyTree([leaf, entry('a:1')], ''), {
      expanded: new Set(),
      compact: true,
      separator: '',
    })
    expect(rows.map((row) => [row.depth, row.segments.map((segment) => segment.text), row.binary])).toEqual([
      [0, ['a:\\xff'], true],
      [0, ['a:1'], false],
    ])
    expect(ancestorPaths(leaf.key, '')).toEqual([])
  })

  it('以分隔符开头的二进制 key 落进空名文件夹，与同样以分隔符开头的文本 key 同处', () => {
    const leaf = binaryEntry(...ascii(':'), 0xff)
    const rows = rowsOf([leaf, entry(':a')], [textKeyId('')])
    expect(rows.map((row) => [row.depth, row.segments[0].text, row.kind, row.binary])).toEqual([
      [0, '', 'ns', false],
      [1, '\\xff', 'key', true],
      [1, 'a', 'key', false],
    ])
    expect(rows[0].path).toBe(textKeyId(''))
    expect(ancestorPaths(leaf.key, ':')).toEqual([textKeyId('')])
  })
})

/*
 * 树的段名与 keyLabel 同一条显示规则（doc/frontend/key-tree.md「显示：keyLabel」）：
 * 含控制字符或长得像转义的文本段显示转义写法，path 与前缀仍是原始段文本。
 */
describe('文本段的显示名', () => {
  it('文件夹名转义，path、前缀与模式仍用原文', () => {
    const rows = rowsOf([entry('a\x01:k'), entry('a\x01:j')], [textKeyId('a\x01')])
    expect(rows.map((row) => [row.depth, row.segments[0].text])).toEqual([
      [0, 'a\\x01'],
      [1, 'j'],
      [1, 'k'],
    ])
    expect(rows[0].path).toBe(textKeyId('a\x01'))
    const prefix = keyIdText(rows[0].path)!
    expect(prefix).toBe('a\x01')
    expect(matchPatternFor(prefix, ':')).toBe('a\x01:*')
    expect(ancestorPaths(textKeyId('a\x01:k'), ':')).toEqual([textKeyId('a\x01')])
  })

  it('文本叶子名转义，path 是 key 的身份', () => {
    const rows = rowsOf([entry('user:\x7f'), entry('user:\\x41'), entry('user:C\\temp')], ['user'])
    const names = new Map(rows.slice(1).map((row) => [row.path as string, row.segments[0].text]))
    expect(names).toEqual(
      new Map([
        ['user:\x7f', '\\x7f'],
        ['user:\\x41', '\\\\x41'],
        ['user:C\\temp', 'C\\temp'],
      ]),
    )
  })

  it('长得像转义的文件夹与真正含控制字符的文件夹显示不同', () => {
    const rows = rowsOf([entry('a\x01:1'), entry('a\\x01:1')])
    const names = rows.map((row) => row.segments[0].text)
    expect(new Set(names).size).toBe(2)
    expect(names).toContain('a\\x01')
    expect(names).toContain('a\\\\x01')
  })

  it('紧凑合并行里每一段各自显示转义名，path 不变', () => {
    const tree = buildKeyTree([entry('\0x:b\x02:1')], ':')
    const [row] = flattenTree(tree, { expanded: new Set(), compact: true, separator: ':' })
    expect(row.segments.map((segment) => segment.text)).toEqual(['\\x00x', 'b\\x02', '1'])
    expect(row.segments.map((segment) => segment.path)).toEqual([
      textKeyId('\0x'),
      textKeyId('\0x:b\x02'),
      textKeyId('\0x:b\x02:1'),
    ])
  })
})
