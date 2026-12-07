param(
    [Parameter(Mandatory)][ValidateSet("x64", "arm64")][string]$Arch,
    [Parameter(Mandatory)][string]$ArtifactDir
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$processor = Get-CimInstance Win32_Processor | Select-Object -First 1 -ExpandProperty Architecture
$cpu = if ($Arch -eq "arm64") { 12 } else { 9 }
if ($processor -ne $cpu) {
    throw "This smoke test requires a native $Arch Windows host"
}
$setup = Get-Item (Join-Path $ArtifactDir "Termy-*-windows-$Arch-Setup.exe")
if ($setup.Name -notmatch "^Termy-(?<version>[0-9A-Za-z.-]+)-windows-$Arch-Setup\.exe$") {
    throw "Unexpected Setup name: $($setup.Name)"
}
$version = $Matches.version
$hashes = Get-Content -LiteralPath (Join-Path $ArtifactDir "conpty-$Arch.json") -Raw | ConvertFrom-Json
$root = Join-Path $env:RUNNER_TEMP "termy-smoke"
$install = Join-Path $root "installed"
$exe = Join-Path $install "termy.exe"
$cli = Join-Path $install "termy-cli.exe"
$env:APPDATA = Join-Path $root "appdata"
$env:LOCALAPPDATA = Join-Path $root "localappdata"
$env:TERMY_INSTANCE_HOME = Join-Path $root "instance"
$config = Join-Path $env:APPDATA "termy"
New-Item -ItemType Directory -Path $config, $env:LOCALAPPDATA, $env:TERMY_INSTANCE_HOME | Out-Null
Set-Content -LiteralPath (Join-Path $config "config.txt") -Value "auto_update = false"

function Invoke-Installer($File, $Arguments) {
    $process = Start-Process -FilePath $File -ArgumentList $Arguments -PassThru
    if (-not $process.WaitForExit(120000)) {
        Stop-Process -Id $process.Id -Force
        throw "Installer timed out: $File"
    }
    if ($process.ExitCode -ne 0) {
        throw "$File exited with code $($process.ExitCode)"
    }
}

function Stop-InstalledProcesses {
    $paths = @($exe, $cli, (Join-Path $install "OpenConsole.exe"))
    Get-Process termy, termy-cli, OpenConsole -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -in $paths } |
        Stop-Process -Force -ErrorAction SilentlyContinue
}

function Assert-NativeExecutable($File) {
    $reader = [System.IO.BinaryReader]::new([System.IO.File]::OpenRead($File))
    try {
        $reader.BaseStream.Position = 0x3c
        $reader.BaseStream.Position = $reader.ReadUInt32()
        $expected = if ($Arch -eq "arm64") { 0xaa64 } else { 0x8664 }
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne $expected) {
            throw "$File is not a $Arch PE executable"
        }
    } finally {
        $reader.Dispose()
    }
}

$flags = '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART'
$installLog = Join-Path $root "setup.log"
try {
    Invoke-Installer $setup.FullName "$flags /CURRENTUSER /DIR=`"$install`" /LOG=`"$installLog`""
    Assert-NativeExecutable $exe
    Assert-NativeExecutable $cli
    foreach ($file in @("conpty.dll", "OpenConsole.exe")) {
        if ((Get-FileHash -LiteralPath (Join-Path $install $file)).Hash -ne $hashes.PSObject.Properties[$file].Value) {
            throw "Installed $file differs from the verified release ConPTY package"
        }
    }
    foreach ($file in @("Microsoft.UI.Xaml.dll", "resources.pri")) {
        if ((Get-Item -LiteralPath (Join-Path $install $file)).Length -eq 0) {
            throw "Installed $file is empty"
        }
    }
    Stop-InstalledProcesses
    $app = Start-Process -FilePath $exe -PassThru
    for ($i = 0; $i -lt 60; $i++) {
        Start-Sleep -Milliseconds 500
        $app.Refresh()
        if ($app.HasExited -or $app.MainWindowHandle -ne 0) { break }
    }
    if ($app.HasExited -or $app.MainWindowHandle -eq 0) {
        throw "Installed Termy did not open a window on native $Arch Windows"
    }
    Write-Host "Installed Termy opened a window on native $Arch Windows"
    & python (Join-Path $PSScriptRoot "../installer/smoke-packaged-pty.py") $cli $version
    if ($LASTEXITCODE -ne 0) { throw "Packaged PTY smoke failed" }
} catch {
    if (Test-Path -LiteralPath $installLog) { Get-Content -LiteralPath $installLog -Tail 40 }
    throw
} finally {
    Stop-InstalledProcesses
    $uninstaller = Join-Path $install "unins000.exe"
    if (Test-Path -LiteralPath $uninstaller) {
        Invoke-Installer $uninstaller $flags
    }
    if (Test-Path -LiteralPath $exe) { throw "Uninstall did not remove termy.exe" }
}
Write-Host "Uninstalled Termy from the disposable preflight directory"
