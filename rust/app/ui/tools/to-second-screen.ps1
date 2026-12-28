# Moves every visible top-level window of a process to the screen that is not the primary one
# (the user watches the primary screen), keeps it on top there without taking the focus, and
# prints each window's new screen rectangle: "x y width height title".
#   pwsh -NoProfile -ExecutionPolicy Bypass -File rust/app/ui/tools/to-second-screen.ps1 <process name> [title part]
# With a title part, the windows whose title holds it go above the others.
# Real clicks (real-click.ps1) then go to these rectangles, never to the primary screen.
param([string]$name, [string]$front)
Add-Type -AssemblyName System.Windows.Forms
Add-Type -Name W -Namespace U -MemberDefinition @'
public delegate bool EnumProc(System.IntPtr h, System.IntPtr l);
[DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc f, System.IntPtr l);
[DllImport("user32.dll")] public static extern bool IsWindowVisible(System.IntPtr h);
[DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(System.IntPtr h, out uint pid);
[DllImport("user32.dll")] public static extern bool GetWindowRect(System.IntPtr h, out RECT r);
[DllImport("user32.dll")] public static extern int GetWindowTextLength(System.IntPtr h);
[DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(System.IntPtr h, System.Text.StringBuilder s, int n);
[DllImport("user32.dll")] public static extern bool SetWindowPos(System.IntPtr h, System.IntPtr after, int x, int y, int w, int hh, uint f);
public struct RECT { public int Left, Top, Right, Bottom; }
'@
$second = [System.Windows.Forms.Screen]::AllScreens | Where-Object { -not $_.Primary } | Select-Object -First 1
if (-not $second) { Write-Error "no second screen"; exit 1 }
$primary = [System.Windows.Forms.Screen]::PrimaryScreen
$pids = @(Get-Process -Name $name -ErrorAction SilentlyContinue | ForEach-Object { $_.Id })
$found = New-Object System.Collections.ArrayList
$cb = [U.W+EnumProc]{ param($h, $l)
    $p = 0; [void][U.W]::GetWindowThreadProcessId($h, [ref]$p)
    if ($pids -contains [int]$p -and [U.W]::IsWindowVisible($h)) { [void]$found.Add($h) }
    return $true }
[void][U.W]::EnumWindows($cb, [System.IntPtr]::Zero)
$top = [System.IntPtr]::new(-1)   # HWND_TOPMOST
foreach ($h in $found) {
    $r = New-Object U.W+RECT; [void][U.W]::GetWindowRect($h, [ref]$r)
    $w = $r.Right - $r.Left; $hh = $r.Bottom - $r.Top
    if ($w -le 1 -or $hh -le 1) { continue }
    $x = $r.Left; $y = $r.Top
    $onSecond = $second.Bounds.Contains($r.Left + [int]($w / 2), $r.Top + [int]($hh / 2))
    if (-not $onSecond) {
        # Same place relative to the screen's centre, kept inside the second screen.
        $wa = $second.WorkingArea; $pa = $primary.WorkingArea
        $x = $wa.X + [int](($wa.Width - $w) / 2) + [int](($r.Left + $w / 2) - ($pa.X + $pa.Width / 2))
        $y = $wa.Y + [int](($wa.Height - $hh) / 2) + [int](($r.Top + $hh / 2) - ($pa.Y + $pa.Height / 2))
        $x = [Math]::Max($wa.X, [Math]::Min($x, $wa.Right - $w))
        $y = [Math]::Max($wa.Y, [Math]::Min($y, $wa.Bottom - $hh))
    }
    # SWP_NOSIZE 0x1 | SWP_NOACTIVATE 0x10
    [void][U.W]::SetWindowPos($h, $top, $x, $y, 0, 0, 0x11)
    $len = [U.W]::GetWindowTextLength($h); $sb = New-Object System.Text.StringBuilder ($len + 1)
    [void][U.W]::GetWindowText($h, $sb, $sb.Capacity)
    "{0} {1} {2} {3} {4}" -f $x, $y, $w, $hh, $sb.ToString()
}
if ($front) {
    foreach ($h in $found) {
        $len = [U.W]::GetWindowTextLength($h); $sb = New-Object System.Text.StringBuilder ($len + 1)
        [void][U.W]::GetWindowText($h, $sb, $sb.Capacity)
        if ($sb.ToString().Contains($front)) { [void][U.W]::SetWindowPos($h, $top, 0, 0, 0, 0, 0x13) }
    }
}
