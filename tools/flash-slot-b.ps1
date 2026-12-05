# OnePlus 12 mainline stage 1 -> slot B only. Slot A (Android) is not touched.
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot ..)

Push-Location out
$bad = Get-Content SHA256SUMS | ForEach-Object {
    $h, $f = $_ -split '\s+', 2
    if ((Get-FileHash $f -Algorithm SHA256).Hash.ToLower() -ne $h) { $f }
}
Pop-Location
if ($bad) { throw "checksum mismatch: $bad" }

function fb { & fastboot @args; if ($LASTEXITCODE) { throw "fastboot $args failed" } }

adb reboot bootloader
fastboot wait-for-device 2>$null
$slot = (& fastboot getvar current-slot 2>&1 | Select-String 'current-slot:\s*(\w)').Matches.Groups[1].Value
if ($slot -ne 'a') { throw "expected current slot a, got '$slot' - stopping" }
$unlocked = (& fastboot getvar unlocked 2>&1 | Select-String 'unlocked:\s*(\w+)').Matches.Groups[1].Value
if ($unlocked -ne 'yes') { throw "bootloader reports unlocked=$unlocked - stopping" }

fb flash boot_b        out\boot.img
fb flash init_boot_b   out\init_boot.img
fb flash vendor_boot_b out\vendor_boot.img
fb flash dtbo_b        out\dtbo.img
fb --disable-verity --disable-verification flash vbmeta_b out\vbmeta_stock.img
fb --set-active=b
fb reboot
Write-Host "Booting slot B. Back to Android: hold Vol-Down + Power -> fastboot, then run back-to-android.ps1"
