param(
    [Parameter(Mandatory)][ValidateSet("x64", "arm64")][string]$Arch,
    [Parameter(Mandatory)][string]$ReleaseDir
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$workflow = Get-Content (Join-Path $PSScriptRoot "../../.github/workflows/release.yml") -Raw
$version = [regex]::Match($workflow, '(?m)^  CONPTY_VERSION: ([0-9]+(?:\.[0-9]+)+)\r?$').Groups[1].Value
$sha512 = [regex]::Match($workflow, '(?m)^  CONPTY_SHA512: ([a-fA-F0-9]{128})\r?$').Groups[1].Value
if (-not $version -or -not $sha512) {
    throw "Could not read the pinned ConPTY version and SHA-512 from release.yml"
}

$work = Join-Path $env:RUNNER_TEMP "release-conpty"
New-Item -ItemType Directory -Path $work | Out-Null
$archive = Join-Path $work "conpty.zip"
$url = "https://api.nuget.org/v3-flatcontainer/microsoft.windows.console.conpty/$version/microsoft.windows.console.conpty.$version.nupkg"
Invoke-WebRequest -Uri $url -OutFile $archive
if ((Get-FileHash -Algorithm SHA512 -LiteralPath $archive).Hash -ne $sha512) {
    throw "ConPTY $version package hash mismatch"
}
[System.IO.Compression.ZipFile]::ExtractToDirectory($archive, $work)
Copy-Item -LiteralPath (Join-Path $work "runtimes/win-$Arch/native/conpty.dll") -Destination $ReleaseDir
Copy-Item -LiteralPath (Join-Path $work "build/native/runtimes/$Arch/OpenConsole.exe") -Destination $ReleaseDir

$hashes = @{}
foreach ($file in @("conpty.dll", "OpenConsole.exe")) {
    $hashes[$file] = (Get-FileHash -LiteralPath (Join-Path $ReleaseDir $file)).Hash
}
New-Item -ItemType Directory -Path "target/dist" -Force | Out-Null
$hashes | ConvertTo-Json | Set-Content "target/dist/conpty-$Arch.json"
Write-Host "Verified and staged release ConPTY $version ($Arch)"
