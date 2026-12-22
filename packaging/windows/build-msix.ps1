# Builds the Microsoft Store package on Windows:
#   packaging/windows/build-msix.ps1            -> target/msix/SkillsMate_<version>_x64.msix
#   packaging/windows/build-msix.ps1 -Install   also installs it and starts the app (as administrator)
#
# The package isn't signed: the Store signs what it publishes. Its identity
# (AppxManifest.xml) is the one Partner Center shows under Product identity.
#
# -Install signs a copy with a certificate made here, trusts that certificate
# on this computer, installs the copy, checks that the app starts, and removes
# all three again.
param([switch]$Install)

$ErrorActionPreference = "Stop"
$root = (Resolve-Path "$PSScriptRoot/../..").Path
$out = Join-Path $root "target/msix"
$layout = Join-Path $out "layout"

# What the Store calls the app: the name and a hash of the publisher.
$family = "HomieLab.SkillsMate_z4h1hhdkd0mtm"

# The newest Windows SDK's copy of a tool.
function SdkTool($name) {
    $tool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\$name" -ErrorAction SilentlyContinue |
        Sort-Object { [version]$_.Directory.Parent.Name } | Select-Object -Last 1
    if (-not $tool) { throw "$name not found: install the Windows SDK" }
    $tool.FullName
}

function Run($exe) {
    & $exe @args
    if ($LASTEXITCODE -ne 0) { throw "$exe failed with code $LASTEXITCODE" }
}

$cargoVersion = (Select-String -Path (Join-Path $root "Cargo.toml") -Pattern '^version = "(.*)"' |
    Select-Object -First 1).Matches[0].Groups[1].Value
# Four numbers; the Store keeps the last one for itself.
$version = "$cargoVersion.0"

Push-Location $root
try { Run cargo build --release --locked -p skillsmate --features ms-store } finally { Pop-Location }

if (Test-Path $out) { Remove-Item $out -Recurse -Force }
New-Item -ItemType Directory -Path (Join-Path $layout "Assets") | Out-Null
Copy-Item (Join-Path $root "target/release/skillsmate.exe") $layout
Copy-Item (Join-Path $PSScriptRoot "Assets/*.png") (Join-Path $layout "Assets")

$source = Join-Path $PSScriptRoot "AppxManifest.xml"
$manifest = [IO.File]::ReadAllText($source).Replace("{VERSION}", $version)
$id = ([xml]$manifest).Package.Identity
$identity = $id.Name
$publisher = $id.Publisher
[IO.File]::WriteAllText((Join-Path $layout "AppxManifest.xml"), $manifest, (New-Object Text.UTF8Encoding $false))

$msix = Join-Path $out "SkillsMate_${cargoVersion}_x64.msix"
Run (SdkTool "makeappx.exe") pack /o /d $layout /p $msix
Write-Host "Built $msix as $identity $version, $publisher"

if (-not $Install) { return }

$copy = Join-Path $out "test-signed.msix"
$cer = Join-Path $out "test.cer"
Copy-Item $msix $copy
# Windows installs a package only when its signer is the manifest's publisher.
$cert = New-SelfSignedCertificate -Type Custom -Subject $publisher -FriendlyName "SkillsMate MSIX test" `
    -KeyUsage DigitalSignature -CertStoreLocation "Cert:\CurrentUser\My" `
    -TextExtension @("2.5.29.37={text}1.3.6.1.5.5.7.3.3", "2.5.29.19={text}")
$trusted = $null
$app = $null
try {
    Export-Certificate -Cert $cert -FilePath $cer | Out-Null
    $trusted = Import-Certificate -FilePath $cer -CertStoreLocation "Cert:\LocalMachine\TrustedPeople"
    Run (SdkTool "signtool.exe") sign /fd SHA256 /sha1 $cert.Thumbprint $copy
    Add-AppxPackage -Path $copy
    $package = Get-AppxPackage -Name $identity
    if (-not $package) { throw "The package didn't install" }
    if ($package.PackageFamilyName -ne $family) { throw "The package is '$($package.PackageFamilyName)', the Store's is '$family'" }
    Write-Host "Installed $($package.PackageFullName) in $($package.InstallLocation)"

    Start-Process "shell:AppsFolder\$($package.PackageFamilyName)!SkillsMate"
    # The window takes a moment; give it 30 s.
    $deadline = (Get-Date).AddSeconds(30)
    do {
        Start-Sleep -Milliseconds 500
        $app = Get-Process skillsmate -ErrorAction SilentlyContinue |
            Where-Object { $_.Path -and $_.Path.StartsWith($package.InstallLocation, [StringComparison]::OrdinalIgnoreCase) } |
            Select-Object -First 1
        if ($app) { $app.Refresh() }
    } until (($app -and $app.MainWindowTitle -eq "SkillsMate") -or (Get-Date) -gt $deadline)
    if (-not $app) { throw "The installed app didn't start" }
    if ($app.MainWindowTitle -ne "SkillsMate") { throw "The app runs, but its window is '$($app.MainWindowTitle)', not 'SkillsMate'" }
    Write-Host "Started from the package, window: '$($app.MainWindowTitle)'"
}
finally {
    if ($app) { Stop-Process -Id $app.Id -ErrorAction SilentlyContinue; $app.WaitForExit(10000) | Out-Null }
    Get-AppxPackage -Name $identity | Remove-AppxPackage
    if ($trusted) { Remove-Item "Cert:\LocalMachine\TrustedPeople\$($trusted.Thumbprint)" }
    Remove-Item "Cert:\CurrentUser\My\$($cert.Thumbprint)"
    Remove-Item $copy, $cer -ErrorAction SilentlyContinue
}
