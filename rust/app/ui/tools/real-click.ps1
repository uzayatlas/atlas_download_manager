# A real click at screen point (x, y) for testing the Slint windows: the pointer moves there,
# waits, clicks and goes back. Orca's clicks move the pointer back at once, so Slint (winit
# gives a button event no position) takes the press at the pointer's previous place.
#   pwsh -NoProfile -ExecutionPolicy Bypass -File rust/app/ui/tools/real-click.ps1 <x> <y>
# Refused on the primary screen unless ATLAS_CLICK_PRIMARY is set.
# x and y are screen pixels: the window's position (orca computer list-windows) plus the point.
param([int]$x,[int]$y)
# Never on the primary screen: the user works there. Move the window first
# (to-second-screen.ps1); -primary allows it when the user asked for it.
Add-Type -AssemblyName System.Windows.Forms
if ([System.Windows.Forms.Screen]::PrimaryScreen.Bounds.Contains($x,$y) -and -not $env:ATLAS_CLICK_PRIMARY) { Write-Error "($x,$y) is on the primary screen; move the window with to-second-screen.ps1"; exit 1 }
Add-Type -Name M -Namespace U -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetCursorPos(int x,int y); [DllImport("user32.dll")] public static extern void mouse_event(uint f,uint dx,uint dy,uint d,System.UIntPtr e); [DllImport("user32.dll")] public static extern bool GetCursorPos(out P p); public struct P { public int X, Y; }'
# Its own point struct: System.Drawing.Point lives in another assembly in Windows PowerShell 5.1
# than in pwsh 7, so the script runs in both.
$p=New-Object U.M+P; [void][U.M]::GetCursorPos([ref]$p)
[void][U.M]::SetCursorPos($x,$y); Start-Sleep -Milliseconds 120
[void][U.M]::SetCursorPos($x+1,$y); Start-Sleep -Milliseconds 80
[U.M]::mouse_event(2,0,0,0,[System.UIntPtr]::Zero); Start-Sleep -Milliseconds 60
[U.M]::mouse_event(4,0,0,0,[System.UIntPtr]::Zero); Start-Sleep -Milliseconds 120
[void][U.M]::SetCursorPos($p.X,$p.Y)
