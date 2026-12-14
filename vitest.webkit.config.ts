import { defineConfig, mergeConfig } from 'vitest/config'
import { playwright } from '@vitest/browser-playwright'
import viteConfig from './vite.config.ts'

/*
 * `npm run test:webkit`：codec 的用例在 Playwright WebKit（JSC）里再跑一遍。
 * `npm test` 跑在 Node（V8）上，而 Linux 的 webview 是 WebKitGTK / JSC，字节逻辑在两个引擎上
 * 可能不一样，见 doc/development.md「测试分层与夹具」。
 *
 * 单独一个配置文件、不写成 vite.config.ts 里的 project：默认的 `vitest run` 只认
 * vitest.config.* / vite.config.*，碰不到这里，`npm test` 的用例集合与环境原样不动。
 * 别名、define、setupFiles 从 vite.config.ts 合并进来，两边跑的是同一份代码与夹具。
 */

/* 浏览器只连本机的 vite server，用不着代理。Windows 上 Playwright 的 WebKit 照环境变量的
   HTTP_PROXY 把发往 127.0.0.1 的请求也交给代理，代理回 503（CLAUDE.md「环境」），
   表现为等满一分钟后报「Failed to connect to the browser session … within the timeout」。 */
const browserEnv = Object.fromEntries(
  Object.entries(process.env).filter(
    (entry): entry is [string, string] =>
      entry[1] !== undefined && !/^(https?|all)_proxy$/i.test(entry[0]),
  ),
)

export default mergeConfig(
  viteConfig,
  defineConfig({
    test: {
      include: ['src/lib/codec/*.test.ts', 'src/lib/codecs.test.ts'],
      browser: {
        enabled: true,
        provider: playwright({ launchOptions: { env: browserEnv } }),
        // 不设的话只在有 CI 环境变量时无头，本地会弹出浏览器窗口
        headless: true,
        instances: [{ browser: 'webkit' }],
      },
    },
    /* 浏览器那侧的 vite server 由 vitest 分配端口（63315 起），不占 1420；
       vite.config.ts 的 strictPort 会被合并过来，这里放开：端口被占时顺延，不报错退出 */
    server: { strictPort: false },
  }),
)
