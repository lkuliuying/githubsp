# GitHubSP 商店同步 Bot

Node.js 24，零 npm 依赖。维护者编辑 `scripts/store-bot/sources.json`，Bot 生成根目录 `index.json`。两者共用 [v1 协议](../../docs/store-catalog-spec.md)。Bot 仅读取公开仓库元数据，不下载、不运行附件。

## 在 GitHubSP 工程更新内置目录

在工程根目录执行。先更新清单中的毫秒时间 `generatedAt`，核对授权、实际 Windows 包和变更说明，然后一起提交清单和生成物。

```powershell
node scripts/store-bot/sync-catalog.mjs --offline-build --sources scripts/store-bot/sources.json --output core/assets/bundled-store-index.json
node scripts/store-bot/validate-catalog.mjs scripts/store-bot/sources.json core/assets/bundled-store-index.json
node --test scripts/store-bot/sync-catalog.test.mjs
```

## 部署到独立仓库

1. 使用公开仓库 `lkuliuying/githubsp-store`，默认分支 `main`。在 GitHubSP 根目录执行以下 PowerShell 命令。目标为旁边一个全新的克隆目录，已有工作副本时跳过克隆并调整路径。

   ```powershell
   git clone https://github.com/lkuliuying/githubsp-store.git ../githubsp-store
   $root = '../githubsp-store'
   New-Item -ItemType Directory -Force -Path "$root/scripts/store-bot","$root/.github/workflows","$root/docs"
   Copy-Item scripts/store-bot/sources.json,scripts/store-bot/sync-catalog.mjs,scripts/store-bot/validate-catalog.mjs,scripts/store-bot/README.md "$root/scripts/store-bot/"
   Copy-Item docs/store-catalog-spec.md "$root/docs/"
   Copy-Item scripts/store-bot/store-sync.yml.example "$root/.github/workflows/sync.yml"
   Set-Location $root
   if (-not (Test-Path -LiteralPath index.json)) {
     node scripts/store-bot/sync-catalog.mjs --offline-build --output index.json
   }
   node scripts/store-bot/validate-catalog.mjs scripts/store-bot/sources.json index.json
   ```

2. 校验成功后检查差异，将以上文件提交并推送至 `main`。在仓库设置中启用 Actions，允许工作流用 `contents: write` 推送目录。分支保护必须允许该写入，需审批的仓库可改用本地 Bot 生成文件走 PR。
3. 工作流自带 `GITHUB_TOKEN`。需要自动摘要时，在 **Settings → Secrets and variables → Actions** 添加 `AI_API_BASE`（含版本路径，例如 `https://api.openai.com/v1`）、`AI_API_KEY`、`AI_MODEL` 三个仓库 Secrets。仅填基础地址，脚本追加 `/chat/completions`。缺少任一项时使用规则摘要。请勿把凭据提交进仓库。
4. 在默认分支运行 **Actions → Sync GitHubSP store → Run workflow**，检查日志中的仓库告警、根目录提交及 [公开目录](https://raw.githubusercontent.com/lkuliuying/githubsp-store/main/index.json)。之后每天 UTC 03:23（北京时间 11:23）触发，只提交有变化的 `index.json`。

## 本地定时 Bot

在独立仓库的专用干净副本里，用任务计划程序每日执行以下 PowerShell 步骤，工作目录设为该仓库根目录。通过任务账户环境或密钥管理器注入令牌。Git 推送还需单独配置该账户的仓库写权限。和 Actions 任选其一，避免同时写入。

```powershell
git pull --ff-only
if ($LASTEXITCODE) { exit $LASTEXITCODE }
node scripts/store-bot/sync-catalog.mjs --sources scripts/store-bot/sources.json --previous index.json --output index.json
if ($LASTEXITCODE) { exit $LASTEXITCODE }
node scripts/store-bot/validate-catalog.mjs index.json
if ($LASTEXITCODE) { exit $LASTEXITCODE }
git diff --quiet -- index.json
if ($LASTEXITCODE -eq 1) {
  git commit -m "Refresh store index" -- index.json
  if ($LASTEXITCODE) { exit $LASTEXITCODE }
  git push
  exit $LASTEXITCODE
}
exit $LASTEXITCODE
```

首次没有 `index.json` 时省略 `--previous`。默认读取同目录清单、写当前目录 `index.json`、用已有输出做上次快照。显式指定的旧文件丢失或不合法会停止写入。`--offline-build` 完全忽略旧文件与网络。

40 款全部命中时通常要 80 次 GitHub 请求，超过[匿名每小时 60 次的额度](https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api)。本地建议提供只读 `GITHUB_TOKEN`。某条请求失败时仍可成功退出，务必检查标准错误中的告警。若包名改变，先核实上游附件，再更新清单中的规则。
