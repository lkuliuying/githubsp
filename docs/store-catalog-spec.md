# GitHubSP Windows 开源软件商店目录协议 v1

## 分发与信任边界

独立公开仓库 `lkuliuying/githubsp-store` 用 Git 保存编辑记录和静态 JSON，不需要数据库、常驻后端或软件镜像。应用附件仍由各自的 GitHub Releases 提供。目录只描述展示信息和文件名偏好，不含下载地址、安装命令或密钥。

| 文件 | 写入者与用途 |
| --- | --- |
| [scripts/store-bot/sources.json](../scripts/store-bot/sources.json) | 人工精选的完整清单，包括经过核对的初始快照。新增、移除、分类、文案与选包规则只在这里维护。 |
| `index.json` | 独立仓库根目录的完整发布物。读者从 `https://raw.githubusercontent.com/lkuliuying/githubsp-store/main/index.json` 获取。 |
| `core/assets/bundled-store-index.json` | GitHubSP 工程离线构建的同协议副本。首次离线使用时可展示，不能据此保证附件仍可下载。 |

客户端接入时应先验证整个远端目录，再原子更新缓存。网络失败、未知版本或校验失败时沿用上次有效缓存，没有缓存才使用内置目录。按 `id` 记录选中项，仓库变化时重新确认来源。下载前重新读取官方附件列表，保留 GitHubSP 的确认步骤，不自动执行。把所有文本当作纯文本，禁止解释为 HTML、脚本、命令或可点击的任意 URL。只允许显式的 `homepage` 用作官网链接。客户端接入不在本批交付范围内。

## 数据格式

两个 JSON 文件使用完全相同的严格结构，UTF-8 无 BOM。未标可选的字段均必填，不接收 `null` 或额外字段。所有字符串非空，首尾无空白，禁止控制字符与双向覆盖或隔离控制符。默认最多 500 个 Unicode 码点。字符串列表非空、元素不重复、每项最多 80 个码点。所有时间为 Unix 毫秒整数，适用范围 `1000000000000` 到 `8640000000000000`，不得填秒数或日期文本。

| 根字段 | 类型与语义 |
| --- | --- |
| `schemaVersion` | 数字常量 `1`。增删字段或修改枚举等不兼容变更须升级版本。 |
| `generatedAt` | 源清单最近编制时间或发布物最近生成时间。离线构建保留源时间，联网内容没变时保留原发布时间。不能用它代替单个软件的发布时间。 |
| `sourceRepo` | 固定字符串 `lkuliuying/githubsp-store`，表示目录来源。 |
| `categories` | 八个分类，严格按下表顺序。`id` 用于引用，`name` 用于显示，布尔值 `highlight` 控制置顶强调。 |
| `collections` | 至少四个装机合集，数组顺序为展示顺序。 |
| `apps` | 非空应用数组。首批 40 款，覆盖全部分类，其中 AI 至少 10 款。数量属于本批选品验收条件，协议允许后续扩充。 |

| id | name | highlight |
| --- | --- | --- |
| ai | AI 软件专区 | true |
| productivity | 办公效率 | false |
| media | 影音图像 | false |
| files | 下载与传输 | false |
| system | 系统增强 | false |
| network | 网络工具 | false |
| notes | 笔记与写作 | false |
| dev | 开发辅助 | false |

### 合集

`id` 和软件 ID 各自在所属数组内唯一，均为最长 80 个字符的 kebab-case，匹配 `^[a-z0-9]+(?:-[a-z0-9]+)*$`。`title` 是展示标题，`description` 说明适用场景，`badge` 是短角标，三者均为字符串。`appIds` 是有序软件 ID 列表，每项必须存在于 `apps`，允许跨合集复用。移除软件须同时移除所有引用。合集仅推荐软件，不授权批量安装。

首批包括「免费开源 AI 神器入门」「Windows 新机必装开源软件」「视频与内容创作工具箱」「效率与桌面增强合集」。

### 软件 apps[]

| 字段 | 类型与语义 |
| --- | --- |
| `id` | 稳定字符串标识，改名时保留，禁止分配给无关软件。 |
| `repository` | 唯一的 `owner/repo`，重复判断忽略大小写。owner 为 1–39 个 ASCII 字母、数字或非连续的内部连字符，repo 为 1–100 个字母、数字、点、下划线或连字符，不接受单点和双点。只填仓库名，不带协议、查询参数或路径。 |
| `name` | 中文常用名或中英双名，最多 100 字，便于搜索。 |
| `tagline` | 一句含中文的通俗卖点，含标点最多 40 字。 |
| `summary` | 2–3 句中文，逐句以 。！？ 之一结束。说明用途、开源与免费范围、上手难度及额外服务费用或硬件门槛。 |
| `category` | 唯一主分类，必须是上表中的 ID。 |
| `tags` | 3–5 个搜索关键词，例如 `["AI聊天","本地模型","中文界面"]`。 |
| `featured` | 布尔值，是否由编辑推荐。与分类高亮互相独立。 |
| `beginnerBadges` | 大众提示列表，例如「中文界面」「免费开源」「便携免安装」「需自备API」「支持本地模型」。需区分客户端免费和服务收费。 |
| `gpuHint` | `none` 无额外显卡提示，`optional_gpu` 提示显卡加速或兼容性，`recommended_vram_8g` 建议 8 GB 显存以运行较大的本地模型。均为选购提示，具体硬件要求以介绍和上游为准。 |
| `installStrategy` | Windows 附件匹配对象，见下节。 |
| `latestSnapshot` | 最近一次确认可用的发布快照，见下节。 |
| `homepage` | 可选 HTTPS 官网。使用公开域名和默认端口，拒绝账号密码、裸 IP、localhost 和本地域名。仅做语法检查，维护者须人工核验归属，Bot 不访问该地址。 |
| `alternativesForKeywords` | 可选关键词列表。用户粘贴只有源码的仓库时，可按项目名和用途匹配同类有 Windows 包的候选，供用户自行选择。不得自动替换仓库。 |

### 安装偏好 installStrategy

- `preferredMode` 为 `installer`（EXE 或 MSI 安装包）、`portable_zip`（完整解压后运行）或 `portable_exe`（单文件直接运行）。
- `assetPatterns` 是规则对象，每个键对应一条文件名通配符，不是数组、正则表达式或 URL。单条最长 200 字。按首选方式必须提供 `installerX64` 或对应后缀的 `portableX64`，其余按实际发布情况选填。
- `executableHint` 可选，只能是主程序的单个 `.exe` 文件名，例如 `Cherry Studio.exe`，最多 255 字。不能包含路径或参数，不作为执行指令。
- `smartScreenTip` 是布尔值。为真时提示用户理解 Windows SmartScreen 提醒、核对发布者和官方校验信息，不指示用户绕过保护。

| 规则键 | 用途 |
| --- | --- |
| `installerX64`、`installerArm64` | 各架构安装包，后缀 `.exe` 或 `.msi`。 |
| `portableX64`、`portableArm64` | 各架构便携包，后缀 `.zip` 或 `.exe`。 |
| `gpuCudaX64`、`cpuX64` | x64 专用 CUDA 加速版、CPU 版，后缀 `.zip` 或 `.exe`。不能仅凭显存推断 CUDA 兼容性。 |

沿用 GitHubSP 文件名匹配规则，ASCII 大小写不敏感，匹配完整名称。`*` 匹配零到多个字符，`?` 匹配一个字符。`{version}` 分别尝试完整 tag 和去掉开头 v/V 的 tag。例如 `Cherry-Studio-{version}-win-x64-setup.exe` 能匹配 v2.2.8 的 `Cherry-Studio-2.2.8-win-x64-setup.exe`。优先用精确规则区分图形版、命令行版、运行库和调试包。不要用 `*.zip` 笼统猜测平台。匹配多个时仍需手动选择。

### 离线快照 latestSnapshot

| 字段 | 语义 |
| --- | --- |
| `tag` | 上游原始 Release 标签，最长 200 字，保留版本前缀。构造页面链接时对标签编码，不能直接拼成本地路径。 |
| `publishedAt` | 上游 `published_at` 转换为毫秒时间戳。 |
| `summaryZh` | 最多 300 字的中文更新要点，通常 2–3 句。仅概述发布说明能支持的内容。 |
| `stars` | 可选，非负安全整数，表示同步时的 GitHub Star 数。缺省表示未采集，不能当作零。 |

## 同步与失败处理

1. 严格验证源和上次发布物。以源清单决定收录范围和展示信息，只为 ID 和仓库同时相同的条目继承整份快照，否则使用清单种子。首次构建没有旧文件时也以种子为准。
2. 依次调用 [最新正式发布接口](https://docs.github.com/en/rest/releases/releases#get-the-latest-release) 和 [仓库接口](https://docs.github.com/en/rest/repos/repos#get-a-repository)。只读取已上传且大小大于零的 Release 附件，必须命中首选 Windows x64 规则。排除明显异平台、源码、符号和 ARM 专属文件。只剩备选包也保留旧快照，等待编辑核实。附件名命中不代表签名、安全性或可安装性已验证。
3. 请求失败、数据无效、草稿、预发布或缺包时打印仓库、原因与保留标签，继续其他条目。标签未变时刷新发布日期和星数，保留中文摘要。标签改变且有正文、模型配置齐全时，仅发送最多 12000 个 UTF-16 单元的公开说明给指定服务。无配置、空正文、超时或输出不合规时，用规则识别修复、安全、性能和功能更新，无法判断则提示查阅原文。GitHub 令牌与模型密钥分开使用，不跟随 HTTP 重定向。
4. 整体再次校验，先写同目录临时文件再重命名。源或旧目录损坏时停止，不能用残缺 JSON 覆盖旧目录。个别条目回退不导致整个任务失败，维护者需查看日志。

## 部署和维护

1. 在独立仓库默认分支 `main` 保持 `scripts/store-bot/` 相对路径，复制 `sources.json`、`sync-catalog.mjs`、`validate-catalog.mjs` 和 README。使用 Node.js 24，无需安装 npm 依赖。首次可从根目录执行 `node scripts/store-bot/sync-catalog.mjs --offline-build --output index.json` 生成种子。已有发布物时跳过这一步。
2. 将 [工作流模板](../scripts/store-bot/store-sync.yml.example) 复制为 `.github/workflows/sync.yml`。提交初始文件，允许 Actions 使用 `contents: write` 写默认分支。内置 `GITHUB_TOKEN` 用于 API 请求和提交。按需配置仓库 Secrets `AI_API_BASE`（含 `/v1` 等版本路径）、`AI_API_KEY`、`AI_MODEL`。兼容服务使用 HTTPS，本机回环地址也允许 HTTP。脚本追加 `/chat/completions`。
3. 在默认分支手动触发一次，检查告警和根目录 `index.json`，访问上述 raw 地址确认匿名可读。模板每天 03:23 UTC 运行，只提交变化的目录。若使用已有定时 Bot，可省略工作流，由专用工作副本拉取最新分支，运行下列命令，校验通过后只提交并推送 `index.json`。不应安排两个发布者并发写入。
4. 桌面项目需要新兜底时，在 GitHubSP 工程更新已审阅的种子、同步调整 `generatedAt` 后离线重建，运行测试。独立仓库的提交不会自动修改已分发客户端。

```powershell
node scripts/store-bot/sync-catalog.mjs --sources scripts/store-bot/sources.json --previous index.json --output index.json
node scripts/store-bot/validate-catalog.mjs scripts/store-bot/sources.json index.json
```

省略 `--previous` 时自动尝试旧输出；首次无文件也可联网初始化。匿名额度不足以稳定完成全量同步，建议给本地任务配置只读 GitHub 令牌。完整复制命令、定时任务、环境变量和内置目录验收见 [Bot 使用说明](../scripts/store-bot/README.md)。
