import type { Messages } from '../types'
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

const en: Messages = {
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

export default en
