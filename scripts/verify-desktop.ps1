param(
    [switch]$Offline,
    [switch]$Package,
    [switch]$IncludeAgentSnapshot,
    [string]$OutputDirectory = 'artifacts/verification/desktop'
)
$ErrorActionPreference = 'Stop'
$verificationRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$utf8 = [System.Text.UTF8Encoding]::new($false)
$verificationOutput = if ([IO.Path]::IsPathRooted($OutputDirectory)) {
    [IO.Path]::GetFullPath($OutputDirectory)
} else {
    [IO.Path]::GetFullPath((Join-Path $verificationRoot $OutputDirectory))
}
if (-not $verificationOutput.StartsWith(($verificationRoot + [IO.Path]::DirectorySeparatorChar), [StringComparison]::OrdinalIgnoreCase)) { throw '验证输出必须位于当前项目中。' }
if (Test-Path -LiteralPath (Join-Path $verificationOutput 'result.json')) { throw '验证结果已存在，请使用新的输出目录。' }
New-Item -ItemType Directory -Path $verificationOutput -Force | Out-Null
$verificationSteps = [Collections.Generic.List[object]]::new()
$verificationPassed = $false
function Invoke-DesktopCheck([string]$Name, [scriptblock]$Run) {
    Write-Output "正在检查：$Name"
    $verificationStarted = Get-Date
    $verificationExit = 1
    $failure = $null
    $log = [System.Text.StringBuilder]::new()
    $previous = $ErrorActionPreference
    try {
        # Windows PowerShell 5.1 将重定向的原生 stderr 包装成 ErrorRecord。
        $ErrorActionPreference = 'Continue'
        $global:LASTEXITCODE = 0
        & $Run 2>&1 | ForEach-Object {
            [void]$log.AppendLine([string]$_)
            Write-Output ([string]$_)
        }
        $verificationExit = $LASTEXITCODE
    } catch {
        $failure = $_.Exception.Message
        [void]$log.AppendLine($failure)
        throw
    } finally {
        $ErrorActionPreference = $previous
        $verificationSteps.Add([ordered]@{ Name=$Name; ExitCode=$verificationExit; Seconds=((Get-Date)-$verificationStarted).TotalSeconds; Error=$failure })
        [IO.File]::WriteAllText((Join-Path $verificationOutput "$Name.log"), $log.ToString(), $utf8)
    }
    if ($verificationExit -ne 0) { throw "$Name 失败，退出码 $verificationExit。" }
}
Push-Location $verificationRoot
try {
    $verificationCargoArgs = @('--locked')
    if ($Offline) { $verificationCargoArgs += '--offline' }
    Invoke-DesktopCheck 'frontend-lint' { pnpm.cmd --dir desktop lint }
    Invoke-DesktopCheck 'frontend-test' { pnpm.cmd --dir desktop test }
    Invoke-DesktopCheck 'frontend-build' { pnpm.cmd --dir desktop build }
    # 管道协议客户端测试只用 Node 内置模块，每次都跑；Harness 与 MCP 测试需要先安装 integrations/agent-tools 的依赖。
    if ($IncludeAgentSnapshot) {
        Invoke-DesktopCheck 'agent-plugin-test' { node --test integrations/agent-tools/tests/*.test.mjs }
    } else {
        Invoke-DesktopCheck 'agent-client-test' { node --test integrations/agent-tools/tests/client.test.mjs }
    }
    Invoke-DesktopCheck 'rust-notices' { node desktop/scripts/notices.mjs --rust }
    Invoke-DesktopCheck 'rust-test' { cargo test -p githubsp-core -p githubsp-desktop @verificationCargoArgs }
    Invoke-DesktopCheck 'rust-clippy' { cargo clippy --workspace --all-targets @verificationCargoArgs -- -D warnings }
    Invoke-DesktopCheck 'rust-format' { cargo fmt --all -- --check }
    if ($Package) {
        Invoke-DesktopCheck 'package' { & (Join-Path $PSScriptRoot 'package-desktop-windows.ps1') -Offline:$Offline -OutputDirectory (Join-Path $verificationOutput 'package') }
    }
    $verificationPassed = $true
} finally {
    $result = [ordered]@{
        Passed=$verificationPassed
        Version=(Get-Content -LiteralPath (Join-Path $verificationRoot 'desktop/package.json') -Raw -Encoding UTF8 | ConvertFrom-Json).version
        Steps=$verificationSteps.ToArray()
        RealNetwork=$false
        CleanSystemInstall=$false
    } | ConvertTo-Json -Depth 5
    [IO.File]::WriteAllText((Join-Path $verificationOutput 'result.json'), $result, $utf8)
    Pop-Location
}
Write-Output "桌面验证通过，证据：$verificationOutput"
