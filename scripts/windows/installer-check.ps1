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
#   4. The installed app: parla.exe is a GUI program (no console window),
#      opens a window that keeps answering messages with no input, and before
#      sign-in closing that window ends the process (nothing left for Task
#      Manager).
#   5. Setup again while the app runs: the "Parla is running" question comes
#      from the wizard's own thread, owned by the wizard, never while its
#      Cancel is disabled (a box that locks the wizard is the PAR-177 hang).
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
  [DllImport("user32.dll")] public static extern IntPtr GetWindow(IntPtr h, uint c);
  [DllImport("user32.dll")] public static extern void keybd_event(byte k, byte s, uint f, UIntPtr e);
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X; public int Y; }
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L; public int T; public int R; public int B; }
  [StructLayout(LayoutKind.Sequential)] public struct LASTINPUTINFO { public uint cbSize; public uint dwTime; }
  public static bool Responds(IntPtr h, uint ms) {
    IntPtr r;
    // WM_NULL, SMTO_ABORTIFHUNG
    return SendMessageTimeout(h, 0, IntPtr.Zero, IntPtr.Zero, 2, ms, out r) != IntPtr.Zero;
  }
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc f, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  // The visible top-level windows of a process, owned ones included (UI
  // Automation lists a box under the window that owns it).
  public static IntPtr[] TopWindows(int pid) {
    var found = new System.Collections.Generic.List<IntPtr>();
    EnumWindows((h, l) => {
      uint p; GetWindowThreadProcessId(h, out p);
      if (p == (uint)pid && IsWindowVisible(h)) found.Add(h);
      return true;
    }, IntPtr.Zero);
    return found.ToArray();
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
$script:OnTick = $null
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
  $script:lastShot = $file
}

# A hash of what a screenshot shows (equal hashes: the window did not repaint).
function ShotHash($hwnd, $name) {
  $script:lastShot = $null
  Shot $hwnd $name
  if (-not $script:lastShot) { return "" }
  return (Get-FileHash $script:lastShot -Algorithm SHA256).Hash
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
    if ([W]::IsHungAppWindow($hwnd) -or -not [W]::Responds($hwnd, 5000)) {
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
    # Setup over a running app: a box the click opened ("Parla is running").
    if ($null -ne $script:OnTick) { & $script:OnTick }
    if (-not [W]::Responds($hwnd, 5000)) { Fail "$label`: hung after the click"; Shot $hwnd "$label-hung"; return $false }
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
      if (-not [W]::Responds($hwnd, 5000)) { Fail "page $page`: hung while installing"; break }
      Start-Sleep -Milliseconds 500
    }
    $text = PageText $el
    # The finish page keeps "Run Parla" checked, as most users leave it:
    # step 4 checks the app it starts.
    if (-not (Advance $p $el 1 "page $page")) { break }
  }
  if (WaitExit $p 30 "interactive finish") { Log "interactive: finished after $page pages" }
  if (-not (Test-Path (Join-Path (InstallDir) "parla.exe"))) { Fail "interactive: no parla.exe in $(InstallDir)" }
}

# 4. The installed app: the one the finish page started (or a fresh launch)
# opens a window that keeps answering messages with no input.
function AppWindow([int]$sec) {
  $deadline = (Get-Date).AddSeconds($sec)
  while ((Get-Date) -lt $deadline) {
    foreach ($ap in Get-Process parla -ErrorAction SilentlyContinue) {
      $w = MainWindow $ap 1
      if ($null -ne $w) { return @($ap, $w) }
    }
    Start-Sleep -Milliseconds 500
  }
  return $null
}

function AppReport {
  Get-Process parla -ErrorAction SilentlyContinue | ForEach-Object { Log "  running: parla pid $($_.Id), $([int]($_.WorkingSet64 / 1KB)) KB, window '$($_.MainWindowTitle)'" }
  Get-ChildItem (Join-Path $env:APPDATA "parla") -Filter "*.log" -Recurse -File -ErrorAction SilentlyContinue |
    ForEach-Object { Log "  $($_.FullName):"; Get-Content $_.FullName -Tail 30 | ForEach-Object { Log "    $_" } }
}

# The PE header's Subsystem field: 2 is a GUI program, 3 a console one (a
# console window opens beside the app).
function Subsystem($exe) {
  $b = [IO.File]::ReadAllBytes($exe)
  $pe = [BitConverter]::ToInt32($b, 0x3C)
  return [BitConverter]::ToUInt16($b, $pe + 0x5C)
}

if (-not $SkipApp -and (Test-Path (Join-Path (InstallDir) "parla.exe"))) {
  $sub = Subsystem (Join-Path (InstallDir) "parla.exe")
  if ($sub -ne 2) { Fail "app: parla.exe has PE subsystem $sub, not 2 (GUI): a console window opens beside the app" }
  else { Log "app: parla.exe is a GUI program" }
  $found = AppWindow 30
  if ($null -eq $found) {
    Log "app: the finish page started none; launching parla.exe"
    $p = Start-Process (Join-Path (InstallDir) "parla.exe") -PassThru
    $found = AppWindow 90
  }
  if ($null -eq $found) {
    Fail "app: no window within 90 s"
    Shot ([IntPtr]::Zero) "app-none"
    AppReport
  } else {
    $ap = $found[0]; $el = $found[1]
    $hwnd = [IntPtr]$el.Current.NativeWindowHandle
    Log "app: pid $($ap.Id), window '$($el.Current.Name)'"
    Shot $hwnd "app-open"
    if (AssertResponsive $hwnd "app idle" 20) { Log "app: responsive for 20 s with no input" }

    # Render stall probe: one key press (Tab moves the focus ring on the
    # welcome page), then no input. The frame must change on its own; a frame
    # that changes only once the mouse moves is the "frozen until I move the
    # mouse" report.
    [W]::SetForegroundWindow($hwnd) | Out-Null
    Start-Sleep 1
    $h0 = ShotHash $hwnd "stall-before"
    [W]::keybd_event(0x09, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 50
    [W]::keybd_event(0x09, 0, 2, [UIntPtr]::Zero)
    Start-Sleep 3
    $h1 = ShotHash $hwnd "stall-after-key"
    $r = New-Object W+RECT; [W]::GetWindowRect($hwnd, [ref]$r) | Out-Null
    [W]::SetCursorPos([int]($r.R - 20), [int]($r.B - 20)) | Out-Null
    [W]::mouse_event(0x1, 2, 2, 0, [UIntPtr]::Zero)
    Start-Sleep 3
    $h2 = ShotHash $hwnd "stall-after-mouse"
    if ($h1 -ne $h0) { Log "app: repainted after a key press with no further input" }
    elseif ($h2 -ne $h1) { Fail "app: a key press repainted only after the mouse moved (render stall)" }
    else { Log "app: render stall probe inconclusive (Tab changed nothing on screen)" }
    Shot ([IntPtr]::Zero) "app-idle-screen"

    # A box from setup other than the wizard ("Parla is running"): it must be
    # owned by the wizard and come while the wizard's Cancel works; a box
    # while Cancel is disabled (the install page's worker thread) locks every
    # wizard button until it is found and answered. Answer it with OK.
    function RerunBoxes($p, $iel, $label) {
      $wiz = [IntPtr]$iel.Current.NativeWindowHandle
      foreach ($h in [W]::TopWindows($p.Id)) {
        if ($h -eq $wiz) { continue }
        $w = $UIA::FromHandle($h)
        Log "$label`: box '$((PageText $w) -replace "`n", " / ")'"
        Shot $h "rerun-box"
        $cancel = Button $iel 2
        if ($null -eq $cancel -or -not [W]::IsWindowEnabled([IntPtr]$cancel.Current.NativeWindowHandle)) {
          Fail "$label`: a box shows while the wizard's Cancel is disabled: the wizard cannot be closed until it is answered"
        }
        if ([W]::GetWindow($h, 4) -ne $wiz) { Fail "$label`: the box is not owned by the wizard and can hide behind other windows" }
        $ok = Button $w 1
        if ($null -ne $ok) { Invoke $ok; Start-Sleep 2 }
      }
    }

    # 5. Setup again while the app runs (an update or a second try): the
    # installer must offer to close the app, close it and finish.
    $p = Start-Process $Setup -PassThru
    $iel = MainWindow $p 60
    if ($null -eq $iel) { Fail "setup over a running app: no installer window" }
    else {
      # Script scope: the block sees this $p and $iel when Advance runs it.
      $script:OnTick = { RerunBoxes $p $iel "setup over a running app" }
      $page = 0
      while (-not $p.HasExited -and $page -lt 12) {
        $page++
        Shot ([IntPtr]$iel.Current.NativeWindowHandle) "rerun-page-$page"
        RerunBoxes $p $iel "rerun page $page"
        $next = Button $iel 1
        $deadline = (Get-Date).AddSeconds(120)
        while (-not $p.HasExited -and $null -ne $next -and -not [W]::IsWindowEnabled([IntPtr]$next.Current.NativeWindowHandle) -and (Get-Date) -lt $deadline) {
          RerunBoxes $p $iel "rerun page $page (installing)"
          Start-Sleep -Milliseconds 500
        }
        if ($p.HasExited) { break }
        if (-not (Advance $p $iel 1 "rerun page $page")) { break }
      }
      $script:OnTick = $null
      if (WaitExit $p 60 "setup over a running app") { Log "setup over a running app: finished after $page pages" }
    }
    $found = AppWindow 60
    if ($null -ne $found) { Log "app after the rerun: pid $($found[0].Id) running" }

    # Close: the window's close button (WM_CLOSE). Before sign-in nothing is
    # left to run in the notification area: the process must end.
    $ap = Get-Process parla -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($null -ne $found) {
      [W]::PostMessage([IntPtr]$found[1].Current.NativeWindowHandle, $WM_CLOSE, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
      Start-Sleep 5
      $left = @(Get-Process parla -ErrorAction SilentlyContinue)
      Log "app: after closing its window, parla processes left: $($left.Count)"
      if ($left.Count -gt 0) { Fail "app: closing the window before sign-in left $($left.Count) parla process(es) running" }
    }
    AppReport
  }
  Get-Process parla -ErrorAction SilentlyContinue | Stop-Process -Force
}

# 3. Cancel and close on every page before the install starts, with Parla
# installed and not running (after steps 4 and 5, which need the app the
# finish page started). Page 1 is the welcome page; the reinstall page shows
# now that Parla is installed.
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


Uninstall


if ($script:failures.Count -gt 0) {
  Log "$($script:failures.Count) failure(s):"
  $script:failures | ForEach-Object { Log "  $_" }
  exit 1
}
Log "all checks passed"
