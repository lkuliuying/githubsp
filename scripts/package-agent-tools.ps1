param(
    [string]$OutputDirectory = 'artifacts/build/agent-tools',
    [switch]$Bundle,
    [switch]$Offline
)
$ErrorActionPreference = 'Stop'
$agentRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$agentSource = Join-Path $agentRoot 'integrations/agent-tools'
$utf8 = [System.Text.UTF8Encoding]::new($false)
$agentOutput = if ([IO.Path]::IsPathRooted($OutputDirectory)) {
    [IO.Path]::GetFullPath($OutputDirectory)
} else {
    [IO.Path]::GetFullPath((Join-Path $agentRoot $OutputDirectory))
}
if (-not $agentOutput.StartsWith(($agentRoot + [IO.Path]::DirectorySeparatorChar), [StringComparison]::OrdinalIgnoreCase)) { throw 'Agent 分发输出必须位于项目内。' }
$agentVersion = (Get-Content (Join-Path $agentSource 'package.json') -Raw -Encoding UTF8 | ConvertFrom-Json).version
$pluginVersion = (Get-Content -LiteralPath (Join-Path $agentSource '.claude-plugin/plugin.json') -Encoding UTF8 -Raw | ConvertFrom-Json).version
if ($agentVersion -notmatch '^\d+\.\d+\.\d+[-+.a-zA-Z0-9]*$' -or $agentVersion -cne $pluginVersion) { throw 'Agent 包与插件版本不一致。' }
$agentTar = Join-Path $agentOutput "dsh-githubsp-$agentVersion.tgz"
$agentBundleName = "GitHubSP-AgentTools-v$agentVersion"
$agentBundle = Join-Path $agentOutput $agentBundleName
if ((Test-Path -LiteralPath $agentTar) -or (Test-Path -LiteralPath $agentBundle) -or (Test-Path -LiteralPath (Join-Path $agentOutput 'agent-package.json'))) { throw 'Agent 分发输出已存在，请使用新目录。' }
New-Item -ItemType Directory -Path $agentOutput -Force | Out-Null
Push-Location $agentSource
try {
    pnpm.cmd pack --pack-destination $agentOutput
    if ($LASTEXITCODE -ne 0) { throw 'Agent 工具包生成失败。' }
} finally { Pop-Location }
$agentFiles = [Collections.Generic.List[string]]::new()
$agentFiles.Add($agentTar)
if ($Bundle) {
    $agentMembers = tar -tf $agentTar
    if ($LASTEXITCODE -ne 0) { throw '无法核对 Agent 工具包内容。' }
    $agentDetails = tar -tvf $agentTar
    if ($LASTEXITCODE -ne 0 -or @($agentDetails).Count -ne @($agentMembers).Count) { throw '无法核对归档条目类型。' }
    foreach ($detail in $agentDetails) {
        if ($detail -notmatch '^[-d]' -or $detail -match ' link to | -> ') { throw '工具包不允许链接或特殊文件。' }
    }
    foreach ($agentMember in $agentMembers) {
        if (-not $agentMember.StartsWith('package/') -or ($agentMember.Split('/') -contains '..') -or $agentMember -match '[\\:]|//') { throw '工具包包含越界路径。' }
    }
    New-Item -ItemType Directory -Path $agentBundle | Out-Null
    tar -xzf $agentTar -C $agentBundle --strip-components=1
    if ($LASTEXITCODE -ne 0) { throw '无法展开 Agent 工具包。' }
    $agentInstallArgs = @('--dir',$agentBundle,'install','--prod','--frozen-lockfile','--ignore-scripts','--node-linker=hoisted')
    if ($Offline) { $agentInstallArgs += '--offline' }
    & pnpm.cmd @agentInstallArgs
    if ($LASTEXITCODE -ne 0) { throw '无法组装锁定的 MCP 运行依赖。' }
    # 运行时无需 pnpm.cmd 的本机缓存索引；仅移除本次分发目录内已知的机器路径元数据。
    foreach ($agentMetadata in @('node_modules/.modules.yaml','node_modules/.pnpm-workspace-state-v1.json')) {
        $agentMetadataPath = [IO.Path]::GetFullPath((Join-Path $agentBundle $agentMetadata))
        if (-not $agentMetadataPath.StartsWith(($agentBundle + [IO.Path]::DirectorySeparatorChar),[StringComparison]::OrdinalIgnoreCase)) { throw '分发元数据路径越界。' }
        if (Test-Path -LiteralPath $agentMetadataPath) { Remove-Item -LiteralPath $agentMetadataPath }
    }
    $agentZip = Join-Path $agentOutput "$agentBundleName.zip"
    Compress-Archive -LiteralPath $agentBundle -DestinationPath $agentZip -CompressionLevel Optimal -Force
    $agentFiles.Add($agentZip)
    $stage = (Resolve-Path -LiteralPath $agentBundle).ProviderPath
    if ($stage -ne [IO.Path]::GetFullPath($agentBundle) -or (Get-Item -LiteralPath $stage).Attributes.HasFlag([IO.FileAttributes]::ReparsePoint)) { throw 'Agent 暂存目录已变化。' }
    Remove-Item -LiteralPath $stage -Recurse -Force
    $agentSkillZip = Join-Path $agentOutput "GitHubSP-Skill-v$agentVersion.zip"
    Compress-Archive -LiteralPath (Join-Path $agentSource 'skills/githubsp-release-workflows') -DestinationPath $agentSkillZip -CompressionLevel Optimal -Force
    $agentFiles.Add($agentSkillZip)
}
$agentRecords = foreach ($agentFile in $agentFiles) { [ordered]@{ Name=[IO.Path]::GetFileName($agentFile); Bytes=(Get-Item -LiteralPath $agentFile).Length; Sha256=(Get-FileHash -LiteralPath $agentFile -Algorithm SHA256).Hash.ToLowerInvariant() } }
$manifest = [ordered]@{ Version=$agentVersion; Published=$false; Runtime='Node.js 22.19+ 或 24+'; Harness=(Get-Content (Join-Path $agentSource 'package.json') -Raw -Encoding UTF8 | ConvertFrom-Json).engines.dsh; Files=@($agentRecords) } | ConvertTo-Json -Depth 5
[IO.File]::WriteAllText((Join-Path $agentOutput 'agent-package.json'), $manifest, $utf8)
Write-Output "Agent 分发已生成：$agentOutput"
