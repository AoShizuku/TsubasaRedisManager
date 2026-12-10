/*
 * 中文词典是源头：`Messages` 类型由它推出，英文词典照它对齐。
 * 一个界面区域一个命名空间、一个文件，条目在命名空间里自由嵌套。见 doc/frontend/i18n.md「词典」。
 */
import common from './common'
import errors from './errors'
import capabilities from './capabilities'
import tasks from './tasks'
import update from './update'
import shell from './shell'
import tools from './tools'
import sidebar from './sidebar'
import browser from './browser'
import connection from './connection'
import keyWrite from './keyWrite'
import batch from './batch'
import ttl from './ttl'
import viewer from './viewer'
import hll from './hll'
import bitmap from './bitmap'
import stream from './stream'
import streamGroups from './streamGroups'
import json from './json'
import format from './format'
import codec from './codec'
import settings from './settings'
import transfer from './transfer'

export default {
  common,
  errors,
  capabilities,
  tasks,
  update,
  shell,
  tools,
  sidebar,
  browser,
  connection,
  keyWrite,
  batch,
  ttl,
  viewer,
  hll,
  bitmap,
  stream,
  streamGroups,
  json,
  format,
  codec,
  settings,
  transfer,
}
