<#
.SYNOPSIS
  Builds Termy's Windows release: a portable ZIP and, when Inno Setup is installed, a setup.exe.

.DESCRIPTION
  Untested: written on Linux without a Windows machine. Run from a checkout in PowerShell 7 or
  Windows PowerShell 5.1 with the MSVC Rust toolchain:

    scripts\package-windows.ps1                 # x64, dist profile
    scripts\package-windows.ps1 -Arch arm64
    scripts\package-windows.ps1 -NoBuild        # reuse target\<triple>\dist\termy.exe

  Output in target\package: Termy-VERSION-windows-ARCH.zip, its SHA-256, and
  Termy-VERSION-windows-ARCH-setup.exe when iscc.exe (Inno Setup 6) is on PATH.
  The executable is not code-signed; sign termy.exe (signtool) before zipping for a public release.
#>
param(
  [ValidateSet("x64", "arm64")] [string] $Arch = "x64",
  [string] $BuildProfile = "dist",
  [switch] $NoBuild
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$triple = if ($Arch -eq "x64") { "x86_64-pc-windows-msvc" } else { "aarch64-pc-windows-msvc" }

$pkgid = cargo pkgid --manifest-path "$root\Cargo.toml" -p termy
$version = $pkgid.Substring($pkgid.LastIndexOf("@") + 1)

if (-not $NoBuild) {
  Write-Host "==> Building termy $version for $triple ($BuildProfile)"
  cargo build --manifest-path "$root\Cargo.toml" --profile $BuildProfile -p termy --target $triple --locked
  if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
}
$exe = Join-Path $root "target\$triple\$BuildProfile\termy.exe"
if (-not (Test-Path $exe)) { throw "no executable at $exe" }

$out = Join-Path $root "target\package"
$stage = Join-Path $out "stage-windows"
Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $stage | Out-Null
Copy-Item $exe $stage
Copy-Item "$root\LICENSE", "$root\README.md", "$root\config.example.toml" $stage
Copy-Item "$root\crates\app\assets\SymbolsNerdFontMono-LICENSE.txt" $stage
Copy-Item "$root\crates\engine\src\config\themes\collection-LICENSE" (Join-Path $stage "themes-LICENSE")

$name = "Termy-$version-windows-$Arch"
$zip = Join-Path $out "$name.zip"
Remove-Item -Force $zip -ErrorAction SilentlyContinue
Write-Host "==> Writing $zip"
Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $zip
(Get-FileHash -Algorithm SHA256 $zip).Hash.ToLower() + "  $name.zip" | Set-Content (Join-Path $out "$name.zip.sha256")

$iscc = Get-Command iscc.exe -ErrorAction SilentlyContinue
if ($iscc) {
  Write-Host "==> Compiling the installer"
  & $iscc.Source "/DMyAppVersion=$version" "/DMyArch=$Arch" "/DMySource=$stage" "/DMyOutputDir=$out" `
    (Join-Path $root "packaging\windows\termy.iss")
  if ($LASTEXITCODE -ne 0) { throw "iscc failed" }
} else {
  Write-Host "==> Skipping the installer: iscc.exe (Inno Setup 6) is not on PATH"
}
Get-ChildItem $out -File | Format-Table Name, Length
