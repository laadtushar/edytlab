# Answer a native Windows dialog the app opened, through UI Automation.
#   dialog.ps1 file <path> [shot.png]   file or folder chooser: type the path, press the default button
#   dialog.ps1 button <name> [shot.png] message box: press the button with that name (OK, Yes, ...)
# Throwaway helper for the #866 simulated-microphone run.
param([string]$Mode, [string]$Arg, [string]$Shot = "")
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Windows.Forms, System.Drawing
$A = [System.Windows.Automation.AutomationElement]
$T = [System.Windows.Automation.TreeScope]
$C = [System.Windows.Automation.Condition]

function Find-Dialog([int]$timeoutMs = 20000) {
  $deadline = (Get-Date).AddMilliseconds($timeoutMs)
  $cls = New-Object System.Windows.Automation.PropertyCondition($A::ClassNameProperty, "#32770")
  while ((Get-Date) -lt $deadline) {
    $d = $A::RootElement.FindFirst($T::Descendants, $cls)
    if ($d) { return $d }
    Start-Sleep -Milliseconds 250
  }
  throw "no dialog appeared"
}

function Save-Shot([string]$file) {
  if (-not $file) { return }
  $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
  $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
  $bmp.Save($file, [System.Drawing.Imaging.ImageFormat]::Png)
  $g.Dispose(); $bmp.Dispose()
}

function Invoke-El($el) {
  $el.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
}

Add-Type -TypeDefinition @"
using System; using System.Text; using System.Runtime.InteropServices;
public static class W32 {
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumChildWindows(IntPtr p, EnumProc f, IntPtr l);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern int GetDlgCtrlID(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern IntPtr GetParent(IntPtr h);
  public static string Text(IntPtr h) { var t = new StringBuilder(1024); SendMessage(h, 0x000D, (IntPtr)1024, t); return t.ToString(); }
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr SendMessage(IntPtr h, uint m, IntPtr w, StringBuilder l);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr SendMessage(IntPtr h, uint m, IntPtr w, string l);
  // The file-name box: an Edit whose own id, or its combo box's id, is 1148 (Open), 1001 (Save)
  // or 1152 (folder chooser). UI Automation hides it on Windows Server 2025; Win32 still sees it.
  public static IntPtr FindNameEdit(IntPtr dlg) {
    // Prefer 1148 (the file-name combo box of Open and Save), then 1152, then 1001.
    IntPtr[] hits = new IntPtr[3]; int[] ids = { 1148, 1152, 1001 };
    EnumChildWindows(dlg, (h, l) => {
      var c = new StringBuilder(64); GetClassName(h, c, 64);
      if (c.ToString() == "Edit") {
        for (IntPtr x = h; x != IntPtr.Zero && x != dlg; x = GetParent(x)) {
          int k = Array.IndexOf(ids, GetDlgCtrlID(x));
          if (k >= 0) { if (hits[k] == IntPtr.Zero) hits[k] = h; break; }
        }
      }
      return true; }, IntPtr.Zero);
    foreach (var h in hits) if (h != IntPtr.Zero) return h;
    return IntPtr.Zero;
  }
  public static IntPtr FindButton(IntPtr dlg, string want, out string seen) {
    IntPtr hit = IntPtr.Zero; var all = new StringBuilder();
    EnumChildWindows(dlg, (h, l) => {
      var c = new StringBuilder(64); GetClassName(h, c, 64);
      if (c.ToString() == "Button") {
        var t = new StringBuilder(128); GetWindowText(h, t, 128);
        string n = t.ToString().Replace("&", "");
        all.Append(n + "#" + GetDlgCtrlID(h) + " ");
        if (hit == IntPtr.Zero && string.Equals(n, want, StringComparison.OrdinalIgnoreCase)) hit = h;
      }
      return true; }, IntPtr.Zero);
    seen = all.ToString(); return hit;
  }
  public static IntPtr Find(IntPtr dlg, out string seen) {
IntPtr hit = IntPtr.Zero; var all = new StringBuilder();
EnumChildWindows(dlg, (h, l) => {
  var c = new StringBuilder(64); GetClassName(h, c, 64);
  if (c.ToString() == "Button") {
    var t = new StringBuilder(128); GetWindowText(h, t, 128);
    string n = t.ToString().Replace("&", "");
    all.Append(n + "#" + GetDlgCtrlID(h) + " ");
    if (hit == IntPtr.Zero && (GetDlgCtrlID(h) == 1 || n == "Select Folder" || n == "Open" || n == "Save")) hit = h;
  }
  return true; }, IntPtr.Zero);
seen = all.ToString(); return hit;
  }
}
"@

$dlg = Find-Dialog
Start-Sleep -Milliseconds 700
Write-Host "dialog: '$($dlg.Current.Name)'"
Save-Shot $Shot
if ($Mode -eq "file") {
  $editC = New-Object System.Windows.Automation.PropertyCondition($A::ControlTypeProperty, [System.Windows.Automation.ControlType]::Edit)
  $edits = $dlg.FindAll($T::Descendants, $editC)
  # The file-name box (AutomationId 1148 in Open, 1001 in Save; "Folder:" in a folder chooser).
  $edit = $null; $typedIntoAddressBar = $false
  foreach ($e in $edits) { if ($e.Current.AutomationId -in @("1148", "1001", "1152")) { $edit = $e; break } }
  if (-not $edit) { foreach ($e in $edits) { if ($e.Current.Name -match "File name|Folder") { $edit = $e; break } } }
  if ($edit) {
    $edit.SetFocus()
    $edit.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue($Arg)
  } else {
    $hwnd = [IntPtr]$dlg.Current.NativeWindowHandle
    $nameEdit = if ($dlg.Current.Name -match 'Folder') { [IntPtr]::Zero } else { [W32]::FindNameEdit($hwnd) }
    $typedKeys = $false
    if ($nameEdit -ne [IntPtr]::Zero -and $dlg.Current.Name -ne 'Open') {
      # A save chooser takes no notice of WM_SETTEXT (it saved under its default name), but it
      # opens with its name box focused and the name selected: type over it and press Enter.
      Add-Type -Name F2 -Namespace U -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetForegroundWindow(System.IntPtr h);'
      [U.F2]::SetForegroundWindow($hwnd) | Out-Null
      Start-Sleep -Milliseconds 300
      [W32]::SendMessage($nameEdit, 0x00B1, [IntPtr]::Zero, [IntPtr](-1)) | Out-Null  # EM_SETSEL all
      [System.Windows.Forms.SendKeys]::SendWait(($Arg -replace '([+^%~(){}\[\]])', '{$1}'))
      Start-Sleep -Milliseconds 300
      Write-Host "typed the path into the save chooser's name box; it now reads '$([W32]::Text($nameEdit))'"
      [System.Windows.Forms.SendKeys]::SendWait("{ENTER}")
      $typedKeys = $true
    } elseif ($nameEdit -ne [IntPtr]::Zero) {
      # WM_SETTEXT into the file-name box; the default button then opens the full path typed.
      [W32]::SendMessage($nameEdit, 0x000C, [IntPtr]::Zero, $Arg) | Out-Null
      Write-Host "typed the path into the file-name box through Win32; it now reads '$([W32]::Text($nameEdit))'"
    } elseif ($dlg.Current.Name -match 'Folder') {
      # A folder chooser (proven route; its name box would navigate before picking): Alt+D focuses the address bar; Enter there opens the
      # folder, then the default button ("Select Folder") picks the folder that is open. Never do
      # this in a file chooser: Enter on a FILE path in the address bar opens it in its default app.
      Add-Type -Name F -Namespace U -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetForegroundWindow(System.IntPtr h);'
      [U.F]::SetForegroundWindow($hwnd) | Out-Null
      Start-Sleep -Milliseconds 300
      $esc = ($Arg -replace '([+^%~(){}\[\]])', '{$1}')
      [System.Windows.Forms.SendKeys]::SendWait("%d")
      Start-Sleep -Milliseconds 400
      [System.Windows.Forms.SendKeys]::SendWait($esc)
      [System.Windows.Forms.SendKeys]::SendWait("{ENTER}")
      Start-Sleep -Milliseconds 1500
      $typedIntoAddressBar = $true
    } else { throw "no file-name box in '$($dlg.Current.Name)'" }
  }
  Start-Sleep -Milliseconds 300
  if ($typedKeys) { Start-Sleep -Milliseconds 1000; Write-Host "pressed Enter in the save chooser"; exit 0 }
  # The default button is the Button with AutomationId 1 (a list item can carry id 1 too).
  $okC = New-Object System.Windows.Automation.AndCondition(
    (New-Object System.Windows.Automation.PropertyCondition($A::AutomationIdProperty, "1")),
    (New-Object System.Windows.Automation.PropertyCondition($A::ControlTypeProperty, [System.Windows.Automation.ControlType]::Button)))
  $ok = $dlg.FindFirst($T::Descendants, $okC)
  if (-not $ok) {
    $btnC = New-Object System.Windows.Automation.PropertyCondition($A::ControlTypeProperty, [System.Windows.Automation.ControlType]::Button)
    $names = @()
    foreach ($b in $dlg.FindAll($T::Descendants, $btnC)) { $names += "$($b.Current.Name)#$($b.Current.AutomationId)"; if (-not $ok -and $b.Current.Name -match '^(Select Folder|Open|Save|OK)$') { $ok = $b } }
    Write-Host ("buttons: " + ($names -join ', '))
  }
  if ($ok) {
    Write-Host "pressing '$($ok.Current.Name)' with '$Arg'"
    Invoke-El $ok
  } else {
    # UI Automation shows none of the chooser's lower controls on Windows Server 2025:
    # press the default button through Win32 instead (BM_CLICK on its child window).
    $seen = ""
    $h = [W32]::Find([IntPtr]$dlg.Current.NativeWindowHandle, [ref]$seen)
    if ($h -eq [IntPtr]::Zero) { throw "no default button (Win32 buttons: $seen)" }
    Write-Host "BM_CLICK on the default button (Win32 buttons: $seen)"
    [W32]::SendMessage($h, 0xF5, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  }
  # A folder chooser sometimes navigates into the typed folder first; press again if still open.
  Start-Sleep -Milliseconds 1200
  if (-not $typedIntoAddressBar) {
    try { if ($dlg.Current.IsEnabled) { Write-Host "still open, pressing again"; Invoke-El $ok } } catch { }
  }
} elseif ($Mode -eq "button") {
  $btnC = New-Object System.Windows.Automation.PropertyCondition($A::ControlTypeProperty, [System.Windows.Automation.ControlType]::Button)
  $btn = $null
  foreach ($b in $dlg.FindAll($T::Descendants, $btnC)) { if ($b.Current.Name -eq $Arg) { $btn = $b; break } }
  if ($btn) { Invoke-El $btn } else {
    # UI Automation hides a message box's buttons on Windows Server 2025 too: BM_CLICK the Win32 one.
    $seen = ""; $hit = [W32]::FindButton([IntPtr]$dlg.Current.NativeWindowHandle, $Arg, [ref]$seen)
    if ($hit -eq [IntPtr]::Zero) { throw "no button '$Arg' in '$($dlg.Current.Name)' (Win32 buttons: $seen)" }
    [W32]::SendMessage($hit, 0xF5, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  }
  Write-Host "pressed '$Arg'"
} else { throw "mode must be file or button" }
