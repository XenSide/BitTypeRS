# Builds a Bitwarden CLI with shared unlock for install.ps1, until an official CLI release has it.
# Shared unlock lets `bw unlock` take the key of an unlocked Bitwarden desktop app with no prompt,
# and makes `bw lock` lock the desktop app too. Source: bitwarden/clients PR #25069 (not merged).
# Needs PowerShell 7, git and Node.js 24+, plus the server flag described in the README.
# Undo: delete %LOCALAPPDATA%\BitTypeRS\shared-unlock-cli and run install.ps1 again.
param([string]$Tag = 'cli-v2026.11.2')
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$out = "$env:LOCALAPPDATA\BitTypeRS\shared-unlock-cli"
$work = Join-Path ([IO.Path]::GetTempPath()) "bittypers-cli-$PID"
$pr = Invoke-RestMethod 'https://api.github.com/repos/bitwarden/clients/pulls/25069'
if ($pr.merged) { Write-Warning 'PR #25069 is merged: check for an official CLI release and drop this build.' }
git -c core.longpaths=true clone --quiet --depth 1 --branch $Tag https://github.com/bitwarden/clients.git $work
Push-Location $work
try {
    git config core.longpaths true
    Invoke-WebRequest 'https://patch-diff.githubusercontent.com/raw/bitwarden/clients/pull/25069.diff' -OutFile shared-unlock.diff
    # The diff reviewed on 2026-12-21 (PR head 8b323dc). A changed PR needs a new review first.
    if ((Get-FileHash shared-unlock.diff).Hash -ne '5AFEC724C73D2B12B9A1DA359264C9D46CDCB5EA59138095918DAC77549D7E60') {
        throw "PR #25069 changed since it was reviewed (head $($pr.head.sha)). Review the new diff, then update the hash here."
    }
    git apply shared-unlock.diff
    # Desktop 2026.11.2 shares unlock only with browser peers, and treats a proxy started
    # without --client=cli as one. Desktop builds with the PR also share with the CLI.
    $transport = 'apps/cli/src/platform/services/cli-desktop-ipc.transport.ts'
    $text = Get-Content -Raw $transport
    $patched = $text.Replace('spawn(proxyPath, [PROXY_ARG_CLIENT_CLI], {', 'spawn(proxyPath, [], {').Replace('const PROXY_ARG_CLIENT_CLI =', 'export const PROXY_ARG_CLIENT_CLI =')
    if ($patched -notmatch 'spawn\(proxyPath, \[\], \{') { throw "The CLI's proxy start changed; update this script." }
    Set-Content -LiteralPath $transport -Value $patched -NoNewline
    $env:HUSKY = '0'
    npm ci --no-audit --no-fund
    npm --prefix apps/cli run build:oss:prod
    # The official Windows CLI runs on Node.js 22; pkg has no newer base binary.
    Push-Location apps/cli
    npx pkg . --targets node22-win-x64 --output dist/oss/windows/bw.exe
    Pop-Location
    New-Item -ItemType Directory -Force $out | Out-Null
    Copy-Item apps/cli/dist/oss/windows/bw.exe $out -Force
    "$Tag + bitwarden/clients#25069 at $($pr.head.sha), proxy started without --client=cli" | Set-Content (Join-Path $out 'SOURCE.txt')
    Write-Host "Built $out\bw.exe. Run install.ps1 to use it."
} finally {
    Pop-Location
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}
