/** 标题栏、标签栏、状态栏、空白页与通用组件。 */
export default {
  /** 打开连接失败的 toast 标题，`name` 是连接名；原因在 toast 的详情里。 */
  connectionFailed: (name: string) => `${name} 连接失败`,
} as const
