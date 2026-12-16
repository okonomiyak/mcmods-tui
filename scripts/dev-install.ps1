# 手元のチェックアウトをビルドして、開発用のコマンドとして登録する (Windows / PowerShell)。
#
#   powershell -ExecutionPolicy Bypass -File scripts\dev-install.ps1
#   powershell -ExecutionPolicy Bypass -File scripts\dev-install.ps1 -Name mcsrv-tui
#   powershell -ExecutionPolicy Bypass -File scripts\dev-install.ps1 -Uninstall
#
# Windows ではシンボリックリンクに管理者権限か開発者モードが要るので、ビルド結果をコピーする。
# コードを変えたらこのスクリプトを再実行すると、登録したコマンドも新しくなる。
[CmdletBinding()]
param(
    [string]$Name = "mcsrv-tui-dev",
    [string]$BinDir = (Join-Path $env:LOCALAPPDATA "mcsrv-tui\bin"),
    [switch]$DebugBuild,
    [switch]$AddPath,
    [switch]$NoAddPath,
    [switch]$Uninstall
)

$ErrorActionPreference = "Stop"

function Info($msg) { Write-Host "==> $msg" -ForegroundColor Green }
function Warn($msg) { Write-Host "警告: $msg" -ForegroundColor Yellow }
function Die($msg) { Write-Host "エラー: $msg" -ForegroundColor Red; exit 1 }

if ($Name -match '[\\/]' -or $Name -eq "") { Die "-Name にはパスを含まない名前を指定してください: '$Name'" }

$repo = Split-Path -Parent $PSScriptRoot
if (-not (Test-Path (Join-Path $repo "Cargo.toml"))) { Die "リポジトリが見つかりません: $repo" }
$dest = Join-Path $BinDir "$Name.exe"

if ($Uninstall) {
    if (Test-Path $dest) { Remove-Item -Force $dest; Info "削除しました: $dest" }
    else { Info "登録されていません: $dest" }
    exit 0
}

# ---- Rust ----
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    $cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
    if (Test-Path (Join-Path $cargoBin "cargo.exe")) { $env:Path = "$cargoBin;$env:Path" }
}
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Die "cargo が見つかりません。https://rustup.rs/ から Rust を入れてから再実行してください (winget install Rustlang.Rustup でも可)"
}
$rustcVer = ((rustc --version) -split ' ')[1]
if ([version]($rustcVer -replace '-.*$', '') -lt [version]"1.85.0") {
    Die "Rust $rustcVer は古すぎます (1.85 以上が必要)。'rustup update' で更新してください"
}

# ---- ビルド ----
Push-Location $repo
try {
    $rev = (git rev-parse --short HEAD 2>$null); if (-not $rev) { $rev = "?" }
    $branch = (git rev-parse --abbrev-ref HEAD 2>$null); if (-not $branch) { $branch = "?" }
    $dirty = ""
    if (git status --porcelain 2>$null) { $dirty = " (未コミットの変更あり)" }
    $profile_ = if ($DebugBuild) { "debug" } else { "release" }
    Info "ビルドします: $branch @ $rev$dirty ($profile_)"
    if ($DebugBuild) { cargo build --locked } else { cargo build --release --locked }
    if ($LASTEXITCODE -ne 0) { Die "ビルドに失敗しました" }

    $targetDir = $null
    try { $targetDir = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory } catch {}
    if (-not $targetDir) { $targetDir = Join-Path $repo "target" }
    $built = Join-Path $targetDir "$profile_\mcsrv-tui.exe"
    if (-not (Test-Path $built)) { Die "ビルド結果が見つかりません: $built" }
}
finally {
    Pop-Location
}

# ---- 登録 ----
New-Item -ItemType Directory -Force -Path $BinDir | Out-Null
try {
    Copy-Item -Force $built $dest
}
catch {
    Die "$dest を上書きできません。$Name を実行中なら終了してから再実行してください"
}
Info "登録しました: $dest"

# ---- PATH (ユーザー環境変数) ----
$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
$parts = @()
if ($userPath) { $parts = $userPath -split ';' | Where-Object { $_ -ne "" } }
$onPath = $parts | Where-Object { $_.TrimEnd('\') -ieq $BinDir.TrimEnd('\') }

if (-not $onPath) {
    $doAdd = $false
    if ($AddPath) { $doAdd = $true }
    elseif (-not $NoAddPath) {
        $ans = Read-Host "$BinDir がユーザーの PATH にありません。追加しますか? [y/N]"
        $doAdd = $ans -match '^(y|yes)$'
    }
    if ($doAdd) {
        $newPath = (@($parts) + $BinDir) -join ';'
        [Environment]::SetEnvironmentVariable("Path", $newPath, "User")
        $env:Path = "$BinDir;$env:Path"
        Info "ユーザーの PATH に追加しました。ほかのターミナルは開き直すと反映されます"
    }
    else {
        Warn "$BinDir が PATH にありません。追加するには -AddPath を付けて再実行してください"
    }
}

Write-Host ""
Info "完了: '$Name --help' で確認できます"
Write-Host "    コードを変えたら、このスクリプトを再実行すると $Name も新しくなります"
$extra = if ($Name -ne "mcsrv-tui-dev") { " -Name $Name" } else { "" }
Write-Host "    削除: scripts\dev-install.ps1 -Uninstall$extra"
