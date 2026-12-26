// 起本地 Redis（单机 + 3 主 3 从集群 + 能力矩阵）并跑那些 #[ignore] 的端到端测试。
//
//   npm run e2e              起环境、跑测试、留着环境
//   npm run e2e -- --down    只拆环境
//
// 这些测试默认是 ignore 的，因为它们需要一个可写的真实 Redis。别去掉 ignore：
// `npm run check` 必须在没有 Redis 的机器上也能跑。
//
// 为什么要有这个脚本：单元测试喂的是手工构造的 redis::Value，而真正会出错的
// 地方是「真实服务端回什么形状」——分页端点、集群路由、字节保真。这些东西
// 单元测试一条都发现不了。
//
// 为什么是 Node：Node 本来就是开发前提，三个平台共用这一份。另写一份 shell 版，
// 实例矩阵、测试清单、环境变量就要两处同步。子进程一律传参数数组、不经 shell，
// 参数原样到达 docker 与 cargo，不用管哪个 shell 怎么转义引号与空串。
// 只用 Node 内置模块，不加依赖。

import { spawnSync } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'
import { fileURLToPath } from 'node:url'
import { parseArgs, styleText } from 'node:util'

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..')
const MANIFEST = path.join(ROOT, 'src-tauri', 'Cargo.toml')
const CLUSTER_SCRIPT = path.join(ROOT, 'scripts', 'dev', 'redis-cluster.sh')

// 一律绑 127.0.0.1：无认证的 Redis 绝不能监听在对外地址上。
const HOST = '127.0.0.1'
const IMAGE = 'redis:7-alpine'
const STANDALONE_PORT = 6399
const AUTH_PORT = 6398
const AUTH_PASSWORD = 'correct-horse'
const LEGACY_PORT = 6397
const CLUSTER_PORTS = [7000, 7001, 7002, 7003, 7004, 7005]
const CLUSTER_SEED = CLUSTER_PORTS[0]
const READY_TIMEOUT_MS = 60_000

// 关持久化：`--save` 后面跟一个空串就是关掉快照。不经 shell，空串原样作为一个参数到达 redis-server。
const NO_PERSIST = ['--save', '', '--appendonly', 'no']

// 能力探测矩阵（tests/redis_capabilities.rs；Redis 5 也是 tests/redis_stream_write.rs 与 tests/redis_stream_groups.rs 的老语法基线，
// Redis 8 / Valkey 9 / Dragonfly 也是 tests/redis_hash_save.rs 与 tests/redis_hash_field_ttl.rs 的字段 TTL 样本）：身份字段与能力结论只能对着真实服务端定
//
// Valkey 9 钉到 9.2：XACKDEL / XDELEX 是 9.2 加的，tests/redis_stream_groups.rs 的引用策略用例在它上面跑。
// 只写主版本（`9-alpine`）时，docker run 用的是各机器上已缓存的那一版，次版本不同，同一份断言有的机器过、有的不过。
//
// Redis 8 / Redis Stack 7.2 / valkey-bundle / Dragonfly 是 tests/redis_json.rs 的四家 JSON 实现。
// Stack 与 valkey-bundle 的模块由入口脚本加载（Stack 的启动命令就是入口脚本，传 args 会把它换掉、丢掉模块），
// 所以不传 args，关持久化走镜像认的环境变量（env）。值里刻意不带引号：两个入口脚本都把这个变量不加引号地展开，
// 只按空白切开、不处理引号，写成 `--save ""` 到 redis-server 那里是两个引号字符而不是空串；
// `--save` 后面直接跟下一个选项就是关掉快照。
//
// `portVar` 是测试读端口的环境变量名。
const MATRIX = [
  { name: 'tsubasa-redis5', port: 6396, image: 'redis:5-alpine', cli: 'redis-cli', args: ['redis-server', ...NO_PERSIST], portVar: 'TEST_REDIS_5_PORT' },
  { name: 'tsubasa-valkey8', port: 6395, image: 'valkey/valkey:8-alpine', cli: 'valkey-cli', args: ['valkey-server', ...NO_PERSIST], portVar: 'TEST_VALKEY_8_PORT' },
  { name: 'tsubasa-valkey9', port: 6394, image: 'valkey/valkey:9.2-alpine', cli: 'valkey-cli', args: ['valkey-server', ...NO_PERSIST], portVar: 'TEST_VALKEY_9_PORT' },
  { name: 'tsubasa-keydb', port: 6393, image: 'eqalpha/keydb:latest', cli: 'keydb-cli', args: ['keydb-server', ...NO_PERSIST], portVar: 'TEST_KEYDB_PORT' },
  { name: 'tsubasa-dragonfly', port: 6392, image: 'docker.dragonflydb.io/dragonflydb/dragonfly:latest', cli: 'redis-cli', args: [], portVar: 'TEST_DRAGONFLY_PORT' },
  { name: 'tsubasa-redis8', port: 6391, image: 'redis:8-alpine', cli: 'redis-cli', args: ['redis-server', ...NO_PERSIST], portVar: 'TEST_REDIS_8_PORT' },
  { name: 'tsubasa-redis-stack', port: 6390, image: 'redis/redis-stack-server:7.2.0-v18', cli: 'redis-cli', args: [], env: ['REDIS_ARGS=--save --appendonly no'], portVar: 'TEST_REDIS_STACK_PORT' },
  { name: 'tsubasa-valkey-bundle', port: 6389, image: 'valkey/valkey-bundle:latest', cli: 'valkey-cli', args: [], env: ['VALKEY_EXTRA_FLAGS=--save --appendonly no'], portVar: 'TEST_VALKEY_BUNDLE_PORT' },
]

const CONTAINERS = ['tsubasa-local', 'tsubasa-cluster', 'tsubasa-auth', 'tsubasa-legacy', ...MATRIX.map((spec) => spec.name)]

const TESTS = [
  'redis_basic',
  'redis_values',
  'redis_key_write',
  'redis_phase3a',
  'redis_phase3b',
  'redis_phase4c',
  'redis_phase5a',
  'redis_phase5b',
  'redis_import_export',
  'redis_capabilities',
  'redis_hash_save',
  'redis_hash_field_ttl',
  'redis_stream_write',
  'redis_stream_groups',
  'redis_bitmap',
  'redis_binary_keys',
  'redis_json',
  'redis_task_runs',
]

/* ── 子进程 ───────────────────────────────────────────── */

function fail(message) {
  console.error(styleText('red', message))
  process.exit(1)
}

/** 跑一条 docker 命令，收集输出。找不到 docker 直接退出。 */
function docker(args, options = {}) {
  const result = spawnSync('docker', args, { encoding: 'utf8', windowsHide: true, ...options })
  if (result.error?.code === 'ENOENT') fail('找不到 docker：e2e 要本地 Docker 起 Redis')
  return result
}

function dockerRun(name, { ports, env = [], image, command = [] }) {
  const args = ['run', '-d', '--name', name]
  for (const [hostPort, containerPort] of ports) args.push('-p', `${HOST}:${hostPort}:${containerPort}`)
  for (const pair of env) args.push('-e', pair)
  args.push(image, ...command)
  // stderr 直通终端：首次运行要拉镜像，进度与出错原因都在那里
  const result = docker(args, { stdio: ['ignore', 'ignore', 'inherit'] })
  if (result.status !== 0) fail(`起 ${name} 失败，docker 的输出见上`)
}

function removeEnv() {
  // 不存在的容器报错无所谓，其余照删
  docker(['rm', '-f', ...CONTAINERS], { stdio: 'ignore' })
}

/* ── 起环境 ───────────────────────────────────────────── */

function startEnv() {
  console.log(`起单机 Redis (${HOST}:${STANDALONE_PORT})…`)
  dockerRun('tsubasa-local', {
    ports: [[STANDALONE_PORT, 6379]],
    image: IMAGE,
    command: ['redis-server', ...NO_PERSIST],
  })

  // 带密码的实例：用来验证凭据错误是**快速**失败而不是重试到超时
  console.log(`起带密码的 Redis (${HOST}:${AUTH_PORT})…`)
  dockerRun('tsubasa-auth', {
    ports: [[AUTH_PORT, 6379]],
    image: IMAGE,
    command: ['redis-server', ...NO_PERSIST, '--requirepass', AUTH_PASSWORD],
  })

  console.log(`起 Redis 6 兼容性实例 (${HOST}:${LEGACY_PORT})…`)
  dockerRun('tsubasa-legacy', {
    ports: [[LEGACY_PORT, 6379]],
    image: 'redis:6-alpine',
    command: ['redis-server', ...NO_PERSIST],
  })

  // 6 个节点挤在一个容器里，理由见 redis-cluster.sh 头部。
  // 不把脚本 bind mount 进容器，而是读出内容交给 `sh -c`：Windows 客户端连 WSL2 原生 dockerd
  // 或远端守护进程时，宿主机路径（D:\…）不是 Linux 守护进程里的绝对路径，--mount 会直接报错；
  // 经参数数组传脚本内容不依赖宿主机路径映射，对 Docker Desktop、WSL2 原生 docker-ce、
  // Linux 原生与远端守护进程都成立，顺带把 CRLF 归一成 LF。
  console.log(`起集群 (${HOST}:${CLUSTER_PORTS[0]} …${CLUSTER_PORTS.at(-1)})…`)
  const clusterScript = fs.readFileSync(CLUSTER_SCRIPT, 'utf8').replace(/\r\n/g, '\n')
  dockerRun('tsubasa-cluster', {
    ports: CLUSTER_PORTS.map((port) => [port, port]),
    image: IMAGE,
    command: ['sh', '-c', clusterScript],
  })

  for (const spec of MATRIX) {
    console.log(`起 ${spec.image} (${HOST}:${spec.port})…`)
    dockerRun(spec.name, { ports: [[spec.port, 6379]], env: spec.env, image: spec.image, command: spec.args })
  }
}

/** 等每个实例真的可用再跑，不要靠 sleep 猜。已就绪的不再重复探测。 */
async function waitReady() {
  const probes = [
    { name: 'tsubasa-local', command: ['redis-cli', 'ping'], expect: 'PONG' },
    { name: 'tsubasa-cluster', command: ['redis-cli', '-p', String(CLUSTER_SEED), 'cluster', 'info'], expect: 'cluster_state:ok' },
    { name: 'tsubasa-auth', command: ['redis-cli', '-a', AUTH_PASSWORD, 'ping'], expect: 'PONG' },
    { name: 'tsubasa-legacy', command: ['redis-cli', 'ping'], expect: 'PONG' },
    ...MATRIX.map((spec) => ({ name: spec.name, command: [spec.cli, 'ping'], expect: 'PONG' })),
  ]
  const deadline = Date.now() + READY_TIMEOUT_MS
  let pending = probes
  while (pending.length > 0) {
    pending = pending.filter((probe) => {
      const result = docker(['exec', probe.name, ...probe.command], { timeout: 5_000 })
      return !(result.stdout ?? '').includes(probe.expect)
    })
    if (pending.length === 0) return
    if (Date.now() >= deadline) {
      fail(`环境没能在 ${READY_TIMEOUT_MS / 1000} 秒内就绪：${pending.map((probe) => probe.name).join(', ')}`)
    }
    await sleep(500)
  }
}

/* ── 跑测试 ───────────────────────────────────────────── */

function testEnv() {
  const env = {
    TEST_REDIS_HOST: HOST,
    TEST_REDIS_PORT: STANDALONE_PORT,
    TEST_REDIS_AUTH_PORT: AUTH_PORT,
    TEST_REDIS_LEGACY_PORT: LEGACY_PORT,
    ...Object.fromEntries(MATRIX.map((spec) => [spec.portVar, spec.port])),
    PHASE3A_REDIS_HOST: HOST,
    PHASE3A_REDIS_PORT: STANDALONE_PORT,
    PHASE3B_REDIS_HOST: HOST,
    PHASE3B_REDIS_PORT: STANDALONE_PORT,
    PHASE4C_REDIS_HOST: HOST,
    PHASE4C_REDIS_PORT: STANDALONE_PORT,
    PHASE2_HOST: HOST,
    PHASE2_STANDALONE_PORT: STANDALONE_PORT,
    PHASE2_CLUSTER_PORT: CLUSTER_SEED,
  }
  return { ...process.env, ...Object.fromEntries(Object.entries(env).map(([key, value]) => [key, String(value)])) }
}

/** `cargo test --test <target> -- --ignored [filter]`，返回是否通过。 */
function cargoTest(target, filter, env) {
  const args = ['test', '--manifest-path', MANIFEST, '--test', target, '--', '--ignored']
  if (filter) args.push(filter)
  const result = spawnSync('cargo', args, { stdio: 'inherit', env, windowsHide: true })
  if (result.error?.code === 'ENOENT') fail('找不到 cargo：用 rustup 装 Rust 工具链')
  return result.status === 0
}

/* ── 入口 ─────────────────────────────────────────────── */

function parseCli() {
  try {
    return parseArgs({ options: { down: { type: 'boolean', default: false } } }).values
  } catch (error) {
    fail(`${error.message}\n用法：npm run e2e [-- --down]`)
  }
}

const { down } = parseCli()

removeEnv()
if (down) {
  console.log('环境已拆除')
  process.exit(0)
}

startEnv()
await waitReady()

const env = testEnv()
const failed = []
for (const target of TESTS) {
  console.log(`\n--- ${target} ---`)
  if (!cargoTest(target, null, env)) failed.push(target)
}

// phase2 里 TLS / SSH / 哨兵还需要更多环境，这里只跑集群那几条
console.log('\n--- redis_phase2 (cluster) ---')
if (!cargoTest('redis_phase2', 'redis_cluster', env)) failed.push('redis_phase2')

if (failed.length > 0) fail(`\n失败: ${failed.join(', ')}`)
console.log(styleText('green', '\n全部通过。拆环境: npm run e2e -- --down'))
