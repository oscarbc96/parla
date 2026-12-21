# Drives the Windows setup .exe the way a user does, one mouse click per step
# and no other input, and fails on a hang (PAR-177). Run by `mise run release:installer-check`
# on windows-latest (release-build.yml, job windows-installer-check).
#
#   1. Silent: `setup.exe /S` installs and exits, `uninstall.exe /S` removes it.
#   2. Interactive (UI Automation): Next through every page to Finish. After
#      each click the page must change and the window must answer messages
#      within the timeout with no further input (a stuck page that a mouse
#      move releases is the PAR-177 hang).
#   3. Cancel and close: on every page before the install, both Cancel and the
#      title bar close end the installer process.
#   4. The installed app: parla.exe opens a window that keeps answering
#      messages with no input, and Exit (WM_CLOSE, then the process tree)
#      ends it.
#
# Screenshots of every step go to -OutDir (uploaded as a workflow artifact).
param(
  [Parameter(Mandatory = $true)][string]$Setup,
  [string]$OutDir = "target/installer-check",
  [int]$StepTimeoutSec = 20,
  [switch]$SkipApp,
  # mouse: a real click (SendInput at the button), what a user does.
  # message: BM_CLICK posted to the button, no input at all.
  [ValidateSet("mouse", "message")][string]$ClickMode = "mouse"
)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing, System.Windows.Forms
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class W {
  [DllImport("user32.dll")] public static extern bool IsHungAppWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr SendMessageTimeout(IntPtr h, uint m, IntPtr w, IntPtr l, uint f, uint t, out IntPtr r);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT p);
  [DllImport("user32.dll")] public static extern bool GetLastInputInfo(ref LASTINPUTINFO i);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr h, int id);
  [DllImport("user32.dll")] public static extern bool IsWindowEnabled(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int x, int y, uint d, UIntPtr e);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern IntPtr GetAncestor(IntPtr h, uint f);
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X; public int Y; }
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L; public int T; public int R; public int B; }
  [StructLayout(LayoutKind.Sequential)] public struct LASTINPUTINFO { public uint cbSize; public uint dwTime; }
  public static bool Responds(IntPtr h, uint ms) {
    IntPtr r;
    // WM_NULL, SMTO_ABORTIFHUNG
    return SendMessageTimeout(h, 0, IntPtr.Zero, IntPtr.Zero, 2, ms, out r) != IntPtr.Zero;
  }
  public static uint LastInput() {
    var i = new LASTINPUTINFO(); i.cbSize = (uint)Marshal.SizeOf(i); GetLastInputInfo(ref i); return i.dwTime;
  }
}
"@

[W]::SetProcessDPIAware() | Out-Null
$UIA = [System.Windows.Automation.AutomationElement]
$Tree = [System.Windows.Automation.TreeScope]
$WM_CLOSE = 0x10
$WM_SYSCOMMAND = 0x112
$SC_CLOSE = [IntPtr]0xF060
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$script:failures = @()
$script:shot = 0

function Log($msg) { Write-Host "[installer-check] $msg" }
function Fail($msg) { Log "FAIL: $msg"; $script:failures += $msg }

function Shot($hwnd, $name) {
  $script:shot++
  $r = New-Object W+RECT
  if ($hwnd -eq [IntPtr]::Zero) {
    # The whole primary screen.
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $r.L = $b.Left; $r.T = $b.Top; $r.R = $b.Right; $r.B = $b.Bottom
  } elseif (-not [W]::GetWindowRect($hwnd, [ref]$r)) { return }
  $w = $r.R - $r.L; $h = $r.B - $r.T
  if ($w -le 0 -or $h -le 0) { return }
  $bmp = New-Object System.Drawing.Bitmap $w, $h
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.CopyFromScreen($r.L, $r.T, 0, 0, $bmp.Size)
  $file = Join-Path $OutDir ("{0:D2}-{1}.png" -f $script:shot, $name)
  $bmp.Save($file, [System.Drawing.Imaging.ImageFormat]::Png)
  $g.Dispose(); $bmp.Dispose()
}

# The top-level window of $proc with a non-empty title, or $null.
function MainWindow($proc, [int]$timeoutSec) {
  $deadline = (Get-Date).AddSeconds($timeoutSec)
  while ((Get-Date) -lt $deadline) {
    if ($proc.HasExited) { return $null }
    $cond = New-Object System.Windows.Automation.PropertyCondition($UIA::ProcessIdProperty, $proc.Id)
    foreach ($el in $UIA::RootElement.FindAll($Tree::Children, $cond)) {
      $h = [IntPtr]$el.Current.NativeWindowHandle
      if ($h -ne [IntPtr]::Zero -and [W]::IsWindowVisible($h) -and $el.Current.Name) { return $el }
    }
    Start-Sleep -Milliseconds 250
  }
  return $null
}

# Every text in the window: what the user sees on the current page.
function PageText($el) {
  try {
    ($el.FindAll($Tree::Descendants, [System.Windows.Automation.Condition]::TrueCondition) |
      Where-Object { $_.Current.IsOffscreen -eq $false } |
      ForEach-Object { "$($_.Current.ControlType.ProgrammaticName)|$($_.Current.Name)" }) -join "`n"
  } catch { "" }
}

function Button($el, [int]$id) {
  $h = [W]::GetDlgItem([IntPtr]$el.Current.NativeWindowHandle, $id)
  if ($h -eq [IntPtr]::Zero) { return $null }
  return $UIA::FromHandle($h)
}

function Invoke($btn) {
  $h = [IntPtr]$btn.Current.NativeWindowHandle
  if ($ClickMode -eq "message") {
    # BM_CLICK, posted: a click that opens a modal box never blocks the driver.
    [W]::PostMessage($h, 0xF5, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    return
  }
  $r = New-Object W+RECT
  [W]::GetWindowRect($h, [ref]$r) | Out-Null
  [W]::SetForegroundWindow([W]::GetAncestor($h, 2)) | Out-Null
  [W]::SetCursorPos([int](($r.L + $r.R) / 2), [int](($r.T + $r.B) / 2)) | Out-Null
  Start-Sleep -Milliseconds 100
  [W]::mouse_event(0x2, 0, 0, 0, [UIntPtr]::Zero) # left down
  Start-Sleep -Milliseconds 60
  [W]::mouse_event(0x4, 0, 0, 0, [UIntPtr]::Zero) # left up
}

# Fails when the window stops answering messages during $sec seconds.
function AssertResponsive($hwnd, $label, [int]$sec) {
  $deadline = (Get-Date).AddSeconds($sec)
  do {
    if ([W]::IsHungAppWindow($hwnd) -or -not [W]::Responds($hwnd, 2000)) {
      Fail "$label`: window stopped answering messages (hung)"
      return $false
    }
    Start-Sleep -Milliseconds 500
  } while ((Get-Date) -lt $deadline)
  return $true
}

# Clicks the button and waits, with no input, for the page to change.
function Advance($proc, $el, [int]$id, $label) {
  $before = PageText $el
  $btn = Button $el $id
  if ($null -eq $btn) { Fail "$label`: no button $id"; return $false }
  $sw = [Diagnostics.Stopwatch]::StartNew()
  Invoke $btn
  $clicked = [W]::LastInput()
  $hwnd = [IntPtr]$el.Current.NativeWindowHandle
  while ($sw.Elapsed.TotalSeconds -lt $StepTimeoutSec) {
    if ([W]::LastInput() -ne $clicked) { Log "$label`: note: input arrived after the click" }
    if ($proc.HasExited) { return $true }
    if (-not [W]::Responds($hwnd, 2000)) { Fail "$label`: hung after the click"; Shot $hwnd "$label-hung"; return $false }
    $now = PageText $el
    if ($now -ne $before -and $now -ne "") {
      Log ("{0}: next page after {1:N1} s" -f $label, $sw.Elapsed.TotalSeconds)
      return $true
    }
    Start-Sleep -Milliseconds 250
  }
  Shot $hwnd "$label-stuck"
  Fail "$label`: the page did not change within $StepTimeoutSec s without input"
  Diagnose $proc $el $before $label
  return $false
}

# Where a stuck installer waits: the UI thread's stack, and whether one posted
# message (what a mouse move delivers) is enough to unstick it.
function Diagnose($proc, $el, $before, $label) {
  # NSIS installers are 32-bit: the x86 debugger.
  $cdb = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\Debuggers\x86\cdb.exe", "${env:ProgramFiles(x86)}\Windows Kits\10\Debuggers\x64\cdb.exe" -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($cdb) {
    $env:_NT_SYMBOL_PATH = "srv*$env:TEMP\sym*https://msdl.microsoft.com/download/symbols"
    $dump = & $cdb.FullName -p $proc.Id -pvr -c ".reload /f;lm;~*kn 30;qd" 2>&1 | Out-String
    $file = Join-Path $OutDir "$label-stacks.txt"
    Set-Content -Path $file -Value $dump
    Log "$label`: stacks of the stuck installer in $file"
    ($dump -split "`n" | Select-String -Pattern "^\s*[0-9a-f]{2} " | Select-Object -First 60) | ForEach-Object { Log "  $_" }
  } else { Log "$label`: no cdb.exe for a stack dump" }
  $hwnd = [IntPtr]$el.Current.NativeWindowHandle
  [W]::PostMessage($hwnd, 0, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep 5
  $after = PageText $el
  Log "$label`: after one posted WM_NULL the page changed: $($after -ne $before)"
  # What the tester did: move the mouse.
  $p = New-Object W+POINT; [W]::GetCursorPos([ref]$p) | Out-Null
  [W]::SetCursorPos($p.X + 40, $p.Y + 40) | Out-Null
  [W]::mouse_event(0x1, 5, 5, 0, [UIntPtr]::Zero) # relative move
  Start-Sleep 5
  $after = PageText $el
  Log "$label`: after a mouse move the page changed: $($after -ne $before)"
}

function WaitExit($proc, [int]$sec, $label) {
  if (-not $proc.WaitForExit($sec * 1000)) {
    Fail "$label`: process $($proc.Id) still running after $sec s"
    Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
    return $false
  }
  return $true
}

function InstallDir { Join-Path $env:LOCALAPPDATA "Parla" }

function Uninstall {
  $u = Join-Path (InstallDir) "uninstall.exe"
  if (Test-Path $u) {
    $p = Start-Process $u -ArgumentList "/S" -PassThru
    WaitExit $p 120 "silent uninstall" | Out-Null
    # The NSIS uninstaller copies itself to %TEMP% and returns at once.
    $deadline = (Get-Date).AddSeconds(60)
    while ((Test-Path (Join-Path (InstallDir) "parla.exe")) -and (Get-Date) -lt $deadline) { Start-Sleep 1 }
  }
}

$Setup = (Resolve-Path $Setup).Path
Log "setup: $Setup"
Log "click mode: $ClickMode"

# 1. Silent install and uninstall.
Uninstall
$p = Start-Process $Setup -ArgumentList "/S" -PassThru
if (WaitExit $p 180 "silent install") {
  if ($p.ExitCode -ne 0) { Fail "silent install: exit code $($p.ExitCode)" }
  if (-not (Test-Path (Join-Path (InstallDir) "parla.exe"))) { Fail "silent install: no parla.exe in $(InstallDir)" }
  else { Log "silent install: ok" }
}
Uninstall
if (Test-Path (Join-Path (InstallDir) "parla.exe")) { Fail "silent uninstall: parla.exe still there" } else { Log "silent uninstall: ok" }

# 2. Interactive install, Next to Finish.
$p = Start-Process $Setup -PassThru
$el = MainWindow $p 60
if ($null -eq $el) { Fail "interactive: no installer window within 60 s" }
else {
  $hwnd = [IntPtr]$el.Current.NativeWindowHandle
  Log "interactive: window '$($el.Current.Name)'"
  $page = 0
  while (-not $p.HasExited -and $page -lt 12) {
    $page++
    AssertResponsive $hwnd "page $page idle" 5 | Out-Null
    Shot $hwnd "page-$page"
    $next = Button $el 1
    # The install page enables Next when the files are in; wait for it.
    $deadline = (Get-Date).AddSeconds(180)
    while ($null -ne $next -and -not [W]::IsWindowEnabled([IntPtr]$next.Current.NativeWindowHandle) -and (Get-Date) -lt $deadline) {
      if (-not [W]::Responds($hwnd, 2000)) { Fail "page $page`: hung while installing"; break }
      Start-Sleep -Milliseconds 500
    }
    $text = PageText $el
    # The finish page: leave the app closed here; step 4 starts it.
    $run = $el.FindAll($Tree::Descendants, (New-Object System.Windows.Automation.PropertyCondition($UIA::ControlTypeProperty, [System.Windows.Automation.ControlType]::CheckBox)))
    foreach ($c in $run) {
      if ($c.Current.Name -match "Parla") {
        $t = $c.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern)
        if ($t.Current.ToggleState -eq "On") { $t.Toggle() }
      }
    }
    if (-not (Advance $p $el 1 "page $page")) { break }
  }
  if (WaitExit $p 30 "interactive finish") { Log "interactive: finished after $page pages" }
  if (-not (Test-Path (Join-Path (InstallDir) "parla.exe"))) { Fail "interactive: no parla.exe in $(InstallDir)" }
}

# 3. Cancel and close on every page before the install starts. Page 1 is the
# welcome page; the reinstall page shows now that Parla is installed.
foreach ($how in @("cancel", "close")) {
  for ($stop = 1; $stop -le 4; $stop++) {
    $p = Start-Process $Setup -PassThru
    $el = MainWindow $p 60
    if ($null -eq $el) { Fail "$how@$stop`: no installer window"; continue }
    $hwnd = [IntPtr]$el.Current.NativeWindowHandle
    $ok = $true
    for ($i = 1; $i -lt $stop -and $ok; $i++) {
      $text = PageText $el
      # Never start the install here: stop before the page whose Next installs.
      $next = Button $el 1
      if ($null -eq $next) { $ok = $false; break }
      if ($text -match "Install" -and $next.Current.Name -match "Install") { $ok = $false; break }
      $ok = Advance $p $el 1 "$how@$stop page $i"
    }
    if ($p.HasExited) { continue }
    Shot $hwnd "$how-at-$stop"
    $label = "$how on page $stop"
    if ($how -eq "cancel") {
      $c = Button $el 2
      if ($null -eq $c -or -not $c.Current.IsEnabled) { Fail "$label`: Cancel is missing or disabled"; Stop-Process -Id $p.Id -Force; continue }
      Invoke $c
    } else {
      [W]::PostMessage($hwnd, $WM_SYSCOMMAND, $SC_CLOSE, [IntPtr]::Zero) | Out-Null
    }
    # MUI may ask "Are you sure you want to quit?": answer Yes.
    Start-Sleep -Milliseconds 700
    if (-not $p.HasExited) {
      $cond = New-Object System.Windows.Automation.PropertyCondition($UIA::ProcessIdProperty, $p.Id)
      foreach ($w in $UIA::RootElement.FindAll($Tree::Children, $cond)) {
        $yes = Button $w 6
        if ($null -ne $yes) { Shot ([IntPtr]$w.Current.NativeWindowHandle) "$how-at-$stop-confirm"; Invoke $yes }
      }
    }
    if (WaitExit $p 15 $label) { Log "$label`: closed" }
  }
}

# 4. The installed app opens, stays responsive with no input, and exits.
if (-not $SkipApp -and (Test-Path (Join-Path (InstallDir) "parla.exe"))) {
  $exe = Join-Path (InstallDir) "parla.exe"
  $env:PARLA_LOG = "debug"
  # Debug lines in parla.log for the report.
  $dataDir = Join-Path $env:APPDATA "parla"
  New-Item -ItemType Directory -Force -Path $dataDir | Out-Null
  if (-not (Test-Path (Join-Path $dataDir "settings.json"))) {
    Set-Content -Path (Join-Path $dataDir "settings.json") -Value '{ "log": { "level": "debug" } }'
  }
  $p = Start-Process $exe -PassThru -RedirectStandardOutput (Join-Path $OutDir "app-stdout.txt") -RedirectStandardError (Join-Path $OutDir "app-stderr.txt")
  $null = $p.Handle # keeps the exit code readable after exit
  $el = MainWindow $p 90
  if ($null -eq $el) {
    $code = if ($p.HasExited) { "0x{0:X8}" -f $p.ExitCode } else { "still running" }
    Get-Process parla -ErrorAction SilentlyContinue | ForEach-Object { Log "  running: parla pid $($_.Id), $([int]($_.WorkingSet64 / 1KB)) KB, window '$($_.MainWindowTitle)'" }
    Fail "app: no window within 90 s (exit code: $code)"
    Shot ([IntPtr]::Zero) "app-none"
    foreach ($f in @("app-stdout.txt", "app-stderr.txt")) {
      Get-Content (Join-Path $OutDir $f) -Tail 40 -ErrorAction SilentlyContinue | ForEach-Object { Log "  $f`: $_" }
    }
    Get-ChildItem (Join-Path $env:APPDATA "parla") -Recurse -File -ErrorAction SilentlyContinue |
      Where-Object { $_.Name -match "\.(log|txt|json)$" -and $_.Length -lt 2MB } |
      ForEach-Object {
        Log "  file $($_.FullName) ($($_.Length) bytes)"
        if ($_.Name -match "log|crash|main_window|settings.json") { Get-Content $_.FullName -Tail 40 | ForEach-Object { Log "    $_" } }
      }
    Get-WinEvent -FilterHashtable @{ LogName = "Application"; StartTime = (Get-Date).AddMinutes(-5) } -ErrorAction SilentlyContinue |
      Where-Object { $_.Message -match "parla" } | Select-Object -First 5 |
      ForEach-Object { Log "  event $($_.Id) $($_.ProviderName): $($_.Message -replace "\s+", " ")" }
  } else {
    $hwnd = [IntPtr]$el.Current.NativeWindowHandle
    Log "app: window '$($el.Current.Name)'"
    Shot $hwnd "app-open"
    if (AssertResponsive $hwnd "app idle" 20) { Log "app: responsive for 20 s with no input" }
    Shot $hwnd "app-idle"
    [W]::PostMessage($hwnd, $WM_CLOSE, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    Start-Sleep 3
    Log "app: after close, exited=$($p.HasExited)"
  }
  Get-Process parla -ErrorAction SilentlyContinue | Stop-Process -Force
}

Uninstall


if ($script:failures.Count -gt 0) {
  Log "$($script:failures.Count) failure(s):"
  $script:failures | ForEach-Object { Log "  $_" }
  exit 1
}
Log "all checks passed"
