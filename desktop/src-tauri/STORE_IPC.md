# Windows 商店 IPC 对接说明

沿用 `invoke("dispatch", { request: { type: "storeIndex" } })`。所有命令失败时以中文字符串拒绝 Promise。路径为 Windows 路径字符串，时间为 Unix 毫秒，`?` 标记可省略的请求字段。除 `forceRefresh` 外，可选请求字段也接受 `null`。

## 请求与返回

| request.type | 其余请求字段 | 成功返回 |
| --- | --- | --- |
| `bootstrap` | 无 | 原对象追加 `hardware: Hardware`、`defaultInstallRoot: string`、`hasExistingUsage: boolean` |
| `storeIndex` | `forceRefresh?: boolean` | `{ index, source, fetchedAt, etag, refreshError, hardware, installedApps, installJobs }` |
| `storeAlternatives` | `query: string` | 最多 6 个目录中的 `StoreApp`，无匹配返回空数组 |
| `storePreviewInstall` | `Selection` | `{ repository, appId, versionTag, resolution: Resolution, alternatives: Resolution[], smartScreenMessage: string 或 null }` |
| `storeInstall` | `Selection` 和 `Options`，另有 `displayName?: string, watchRepo?: boolean, route?: string` | `{ taskId, job: Job, resolution: Resolution, watchError: string 或 null }` |
| `installCompletedTask` | `taskId: string, mode?: Mode` 和 `Options` | `Job`，等待便携安装完成或向导就绪，失败可再查作业 |
| `installJobs` | 无 | `Job[]`，最近更新在前 |
| `dismissInstallJob` | `taskId: string` | `null`，仅清除 completed、failed、cancelled |
| `installedApps` | 无 | `Installed[]`，每次重新检查路径 |
| `launchInstalledApp` | `appId: string` | `null`，仅启动受托管的便携主程序 |
| `launchInstaller` | `taskId: string` | `Job`，仅接受 ready_to_launch，启动前复核文件 |
| `openInstalledDir` | `appId: string` | `null`，打开便携版目录 |
| `uninstallInstalledApp` | `appId: string` | `{ warnings: string[] }`，仅卸载便携版，快捷方式清理告警不阻断卸载 |
| `pickInstallDirectory` | 无 | 目录字符串，取消返回 `null`。通过原有 `saveSettings` 保存 `settings.store.installRoot` |

`Selection` 和 `Options` 的字段直接放在 request 中。下载沿用上次有效的下载目录，缺省使用数据目录下的 Downloads。线路缺省自动选择，关注和自动拉起缺省关闭，快捷方式缺省沿用 `settings.store`。关注失败时下载已创建，请显示 `watchError` 并保留原任务。

## 字段类型

```ts
type Mode = "installer" | "portable_zip" | "portable_exe"
type Verification = "pending" | "verified" | "unverified" | "failed"
type Selection = { repository: string, appId?: string, mode?: Mode }
type Options = {
  createDesktopShortcut?: boolean
  createStartMenuShortcut?: boolean
  autoLaunchInstaller?: boolean
}
type Hardware = {
  arch: "x64" | "arm64"
  memoryGb: number
  gpus: { name: string, vendor: "NVIDIA" | "AMD" | "Intel" | "Other", vramMb: number | null }[]
}
type Resolution = {
  asset: Asset // 沿用 browse 返回的 Release 附件
  mode: Mode
  reason: string
  smartScreenTip: boolean
  hardwareNote: string | null
}
type Common = {
  appId: string
  repository: string
  displayName: string
  versionTag: string
  installerPath: string | null
  executablePath: string | null
  installDir: string | null
  shortcuts: string[]
  updatedAt: number
  verification: Verification
}
type Job = Common & {
  taskId: string
  mode: Mode
  stage: "downloading" | "verifying" | "installing" | "ready_to_launch" | "completed" | "failed" | "cancelled"
  message: string
  smartScreenTip: boolean
}
type Installed = Common & {
  mode: "installer_launched" | "managed_portable" | "managed_single_exe"
  installedAt: number
  sourceTaskId: string | null
  previousVersions: string[]
  installDirExists: boolean
  executableExists: boolean
  installerExists: boolean
}
```

## 状态同步与提示

- 主窗口监听 `store-install-state`，载荷是完整的 `Job[]`。首次加载及恢复窗口时调用 `installJobs`。以 `taskId` 对应下载进度，作业完成或卸载后重新读取 `installedApps`。作业仅保留在内存中，保留全部未结束项和最近 50 个结束项。重启后可从已完成下载重新发起安装。
- `storeIndex` 缺省只读缓存或内置目录，传 `forceRefresh: true` 请求联网刷新。失败回退时读 `refreshError`。来源 `source` 为 bundled、cache 或 remote，`fetchedAt` 在内置目录为 0，`etag`、`refreshError` 为字符串或 null。[目录结构](../../docs/store-catalog-spec.md)定义了 index 与 StoreApp。
- `hasExistingUsage` 取决于历史任务总数或关注清单是否非空。安装位置用 `snapshot.settings.store.installRoot ?? defaultInstallRoot`，修改根目录不会自动移动旧软件。切回原根目录后可管理原有安装。
- `unverified` 表示缺少可核对的发布方摘要。安装向导只用系统 open 打开。`installer_launched` 表示已发起向导，无法据此判断安装是否成功。系统安装版由 Windows 管理卸载。便携版重装保留旧目录，卸载会清理该应用记录中的当前及历史版本目录。
