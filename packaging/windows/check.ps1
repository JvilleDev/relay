# CI smoke test of the installer: screenshots of the wizard and the app, then the
# silent update that Relay runs on itself (apps/desktop/src/update.rs).
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$setup = "$PWD\dist\Relay-Setup-x64.exe"
$app = "$env:LOCALAPPDATA\Programs\Relay"
New-Item -ItemType Directory -Force screenshots | Out-Null

function Shot($name) {
    $screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $bitmap = New-Object System.Drawing.Bitmap $screen.Width, $screen.Height
    [System.Drawing.Graphics]::FromImage($bitmap).CopyFromScreen(0, 0, 0, 0, $screen.Size)
    $bitmap.Save("$PWD\screenshots\$name.png")
}
function Press($keys) {
    [System.Windows.Forms.SendKeys]::SendWait($keys)
    Start-Sleep 3
}

Start-Process $setup
Start-Sleep 8
Shot '1-welcome'
Press '{ENTER}'
Shot '2-options'
Press '{ENTER}'
Start-Sleep 5
Shot '3-finished'
Press '{ENTER}'   # "Launch Relay" is checked by default.
Start-Sleep 10
Shot '4-app'
if (-not (Test-Path "$app\unins000.exe")) { throw 'Relay was not installed' }

# Update while Relay is running.
Remove-Item "$app\relay.exe"
Start-Process $setup -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/DIR=$app"
Start-Sleep 40
Copy-Item "$env:TEMP\Setup Log*.txt" screenshots
if (-not (Test-Path "$app\relay.exe")) { throw 'The silent update did not install' }
if (-not (Get-Process relay-desktop -ErrorAction SilentlyContinue)) { throw 'Relay did not restart' }
Shot '5-after-update'
Stop-Process -Name relay-desktop -Force
