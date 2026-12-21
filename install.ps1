# Builds BitTypeRS, installs it for the current user and pins the official Bitwarden CLI.
# Run from PowerShell 7 in a checkout, with the Rust toolchain installed.
#   -Server           Your Bitwarden or Vaultwarden URL. Needed on the first install only.
#   -RootCertificate  Optional .cer of a private CA that signed the server certificate.
param(
    [string]$Server,
    [string]$RootCertificate
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$destination = "$env:LOCALAPPDATA\Programs\BitTypeRS"
$cli = Join-Path $destination 'bw.exe'
$app = Join-Path $destination 'bittypers.exe'
$profileDir = "$env:LOCALAPPDATA\BitTypeRS\cli"
$pem = Join-Path $destination 'root.pem'
Push-Location $PSScriptRoot
try {
    cargo build --release --locked
    New-Item -ItemType Directory -Force $destination | Out-Null
    $digest = 'B113BFFFA79CE8AD18A30039B2DD80209FDECC47F7CBF6D7DD0127F259C7C4A1'
    # Built by tools\build-shared-unlock-cli.ps1; see "Shared unlock" in the README.
    $sharedUnlockCli = "$env:LOCALAPPDATA\BitTypeRS\shared-unlock-cli\bw.exe"
    if (Test-Path $sharedUnlockCli) {
        Copy-Item $sharedUnlockCli $cli -Force
        Write-Warning "Using the self-built shared unlock CLI: $(Get-Content (Join-Path (Split-Path $sharedUnlockCli) 'SOURCE.txt'))"
    } elseif (!(Test-Path $cli) -or (Get-FileHash $cli).Hash -ne $digest) {
        $zip = Join-Path $destination 'bw-oss.zip'
        Invoke-WebRequest 'https://github.com/bitwarden/clients/releases/download/cli-v2026.11.2/bw-oss-windows-2026.11.2.zip' -OutFile $zip
        if ((Get-FileHash $zip).Hash -ne '3df4c909169089a7dae44e7b023ddf6a256720535129e1d105181ac728afcf5e') {
            throw 'Unexpected CLI archive SHA-256'
        }
        Expand-Archive $zip -DestinationPath $destination -Force
        Remove-Item $zip
    }
    if (!(Test-Path $sharedUnlockCli) -and ((Get-FileHash $cli).Hash -ne $digest -or (Get-AuthenticodeSignature $cli).Status -ne 'Valid')) {
        throw 'Bitwarden CLI verification failed'
    }
    if ($RootCertificate) {
        $certificate = Get-PfxCertificate -FilePath $RootCertificate
        [IO.File]::WriteAllText($pem, $certificate.ExportCertificatePem())
    }
    # The Bitwarden CLI runs on Node.js, which ignores the Windows certificate store.
    if (Test-Path $pem) { $env:NODE_EXTRA_CA_CERTS = $pem }
    $env:BITWARDENCLI_APPDATA_DIR = $profileDir
    if ($Server) {
        if (!$Server.StartsWith('https://')) { throw 'The server must use HTTPS.' }
        & $cli config server $Server.TrimEnd('/')
    }
    $status = & $cli status --nointeraction | ConvertFrom-Json
    if (!$status.serverUrl) { throw 'Pass -Server https://your.vault on the first install.' }
    if ($status.status -eq 'unauthenticated') {
        # One-time sign-in, here in a real console so two-step login prompts work.
        # The CLI prompts on stderr; the session key on stdout is discarded and locked.
        Write-Output "Sign in to $($status.serverUrl) for BitTypeRS:"
        & $cli login --raw | Out-Null
        & $cli lock | Out-Null
    }
    # Stop-Process returns before Windows releases the running exe, so the copy can fail.
    # -Force and WaitForExit, since the process DACL denies the full-access handle that
    # Stop-Process's owner check and Wait-Process ask for.
    Get-Process bittypers -ErrorAction SilentlyContinue | Stop-Process -Force -PassThru | ForEach-Object { $null = $_.WaitForExit(10000) }
    Copy-Item .\target\release\bittypers.exe $app -Force
    $shell = New-Object -ComObject WScript.Shell
    $shortcut = $shell.CreateShortcut("$([Environment]::GetFolderPath('Programs'))\BitTypeRS.lnk")
    $shortcut.TargetPath = $app
    $shortcut.WorkingDirectory = $destination
    $shortcut.Save()
    # Start with Windows. It starts locked and asks nothing until the first shortcut.
    Set-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name 'BitTypeRS' -Value "`"$app`""
    Write-Output "Installed $app for $($status.serverUrl)"
} finally {
    Pop-Location
}
