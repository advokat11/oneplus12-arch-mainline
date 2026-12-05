# Phone in fastboot (Vol-Down + Power). Switch back to Android on slot A.
# Add -RestoreSlotB to also write the original slot-B images back.
param([switch]$RestoreSlotB)
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot ..)
function fb { & fastboot @args; if ($LASTEXITCODE) { throw "fastboot $args failed" } }

if ($RestoreSlotB) {
    foreach ($p in 'boot_b', 'init_boot_b', 'vendor_boot_b', 'dtbo_b', 'vbmeta_b') {
        fb flash $p "backup\$p.img"
    }
}
fb --set-active=a
fb reboot
