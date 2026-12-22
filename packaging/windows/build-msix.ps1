# Builds the Microsoft Store package on Windows:
#   packaging/windows/build-msix.ps1            -> target/msix/SkillsMate_<version>_x64.msix
#   packaging/windows/build-msix.ps1 -Install   also installs it and starts the app (as administrator)
#
# The package isn't signed: the Store signs what it publishes. Its identity
# (AppxManifest.xml) is the one Partner Center shows under Product identity.
#
# -Install signs a copy with a certificate made here, trusts that certificate
# on this computer, installs the copy, checks that the app starts and that
# skills work from inside the package, and removes all of it again. It leaves
# a picture of the screen with the app open in target/msix/screenshot.png.
#
# Windows keeps what a packaged app creates under AppData to that app, so
# "skills work" is checked from outside: a small program
# (crates/skills-core/examples/package_check.rs, not in the package) installs,
# updates and removes a skill and undoes the removal, each as its own run
# inside the package and in a folder made for it, and after each run this
# script looks for the skill's files and backups on disk.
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

Push-Location $root
try { Run cargo build --release --locked -p skills-core --example package_check } finally { Pop-Location }
$check = Join-Path $root "target/release/examples/package_check.exe"
# Beside the real skills (~/.agents, ~/.claude, ~/.skillsmate), outside AppData.
$testHome = Join-Path $env:USERPROFILE "skillsmate-package-check-$PID"
# Where the check program's probe would be if it didn't run in the package.
$probe = Join-Path $env:LOCALAPPDATA "skillsmate-package-check"
$skill = Join-Path $testHome ".agents\skills\package-check\SKILL.md"
$linked = Join-Path $testHome ".claude\skills\package-check\SKILL.md"
$backups = Join-Path $testHome ".skillsmate\backups"

# Runs one step of the check program inside the package and waits for its
# answer, a file it writes when it is done.
function InPackage($step) {
    $answer = Join-Path $testHome "$step.result"
    Invoke-CommandInDesktopPackage -PackageFamilyName $family -AppId "SkillsMate" -Command $check -Args "`"$testHome`" $step"
    $deadline = (Get-Date).AddSeconds(60)
    while (-not (Test-Path $answer) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 200 }
    if (-not (Test-Path $answer)) { throw "${step}: no answer in $testHome after 60 s. It didn't run, or what it writes can't be seen outside the package" }
    $text = [IO.File]::ReadAllText($answer)
    if ($text -ne "ok") { throw "${step} inside the package: $text" }
}

# Seen from here, outside the package.
function Holds($file, $text) {
    (Test-Path $file) -and [IO.File]::ReadAllText($file).Contains($text)
}

function BackedUp($action, $text) {
    $found = Get-ChildItem $backups -Directory -Filter "*-$action-package-check" -ErrorAction SilentlyContinue |
        Where-Object { Test-Path (Join-Path $_.FullName "manifest.json") }
    if ($text) {
        $found = $found | Where-Object {
            Get-ChildItem $_.FullName -Recurse -File -Filter SKILL.md | Where-Object { Holds $_.FullName $text }
        }
    }
    [bool]$found
}

function Expect($ok, $what) {
    if (-not $ok) { throw "Not on disk outside the package: $what" }
    Write-Host "On disk: $what"
}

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

    New-Item -ItemType Directory -Path $testHome | Out-Null
    InPackage "probe"
    if (Test-Path $probe) { throw "The check program didn't run inside the package: its probe is in $probe for everyone" }
    Write-Host "The check program runs inside the package"

    InPackage "install"
    Expect (Holds $skill "version 1") "the installed skill"
    Expect (Holds $linked "version 1") "the skill in Claude Code's folder"
    Expect (BackedUp "install") "the install's backup"

    InPackage "update"
    Expect (Holds $skill "version 2") "the updated skill"
    Expect (Holds $linked "version 2") "the updated skill in Claude Code's folder"
    Expect (BackedUp "update" "version 1") "the backup of the version before the update"

    InPackage "remove"
    Expect (-not (Test-Path $skill) -and -not (Test-Path $linked)) "the skill is gone from both folders"
    Expect (BackedUp "remove" "version 2") "the backup of the removed skill"

    # A new run that knows only what is on disk, like the app after a restart.
    InPackage "undo"
    Expect (Holds $skill "version 2") "the skill, back after Undo"
    Expect (Holds $linked "version 2") "the skill in Claude Code's folder, back after Undo"

    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    $screen = [Windows.Forms.Screen]::PrimaryScreen.Bounds
    $bitmap = New-Object Drawing.Bitmap $screen.Width, $screen.Height
    $graphics = [Drawing.Graphics]::FromImage($bitmap)
    try {
        $graphics.CopyFromScreen($screen.Location, [Drawing.Point]::Empty, $screen.Size)
        $bitmap.Save((Join-Path $out "screenshot.png"), [Drawing.Imaging.ImageFormat]::Png)
    }
    finally { $graphics.Dispose(); $bitmap.Dispose() }
    Write-Host "Screenshot: $(Join-Path $out "screenshot.png")"
}
finally {
    if ($app) { Stop-Process -Id $app.Id -ErrorAction SilentlyContinue; $app.WaitForExit(10000) | Out-Null }
    Get-AppxPackage -Name $identity | Remove-AppxPackage
    if ($trusted) { Remove-Item "Cert:\LocalMachine\TrustedPeople\$($trusted.Thumbprint)" }
    Remove-Item "Cert:\CurrentUser\My\$($cert.Thumbprint)"
    Remove-Item $copy, $cer -ErrorAction SilentlyContinue
    Remove-Item $testHome, $probe -Recurse -Force -ErrorAction SilentlyContinue
}
