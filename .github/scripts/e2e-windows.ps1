# End-to-end on a Windows desktop: real hotkeys into a real text box.
#  1. Alt+` (hold), let go  -> the clip wheel pastes clip 2 into the text box
#  2. Ctrl+Alt+V, Down, Enter -> the picker pastes clip 2 into the text box
param([string]$Exe, [string]$Out)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class K {
  [DllImport("user32.dll")] static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  public static void Down(byte vk) { keybd_event(vk, 0, 0, UIntPtr.Zero); }
  public static void Up(byte vk) { keybd_event(vk, 0, 2, UIntPtr.Zero); }
}
"@
function Pump($ms) {
  $sw = [Diagnostics.Stopwatch]::StartNew()
  while ($sw.ElapsedMilliseconds -lt $ms) { [System.Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 10 }
}
function Shot($name) {
  $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
  $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
  $bmp.Save("$Out\$name.png"); $g.Dispose(); $bmp.Dispose()
}
function Target() {
  [K]::SetForegroundWindow($form.Handle) | Out-Null
  $tb.Focus() | Out-Null
  Pump 400
}

$form = New-Object System.Windows.Forms.Form
$form.Text = "Paste target"; $form.Width = 520; $form.Height = 220; $form.StartPosition = "Manual"
$form.Location = New-Object System.Drawing.Point 40, 420
$tb = New-Object System.Windows.Forms.TextBox
$tb.Multiline = $true; $tb.Dock = "Fill"; $tb.Font = New-Object System.Drawing.Font "Consolas", 14
$form.Controls.Add($tb)
$form.Show(); Pump 600
[System.Windows.Forms.Cursor]::Position = New-Object System.Drawing.Point 520, 330

$list = & $Exe list | Out-String
"history before:`n$list" | Out-File "$Out\e2e.txt"
$clips = $list -split "`r?`n" | Where-Object { $_ -match "^\d+`t" } | ForEach-Object { ($_ -split "`t", 2)[1] }
$want = $clips[1]

# 1. the clip wheel
Target
[K]::Down(0x12); Pump 60; [K]::Down(0xC0); Pump 30; [K]::Up(0xC0)
Pump 900; Shot "e2e-wheel-open"
[K]::Up(0x12)
Pump 2500; Shot "e2e-wheel-pasted"
$wheel = $tb.Text
"wheel: want '$want', got '$wheel'" | Out-File -Append "$Out\e2e.txt"

# 2. the picker
$list = & $Exe list | Out-String
$clips = $list -split "`r?`n" | Where-Object { $_ -match "^\d+`t" } | ForEach-Object { ($_ -split "`t", 2)[1] }
$want2 = $clips[1]
$tb.Clear(); Target
[K]::Down(0x11); [K]::Down(0x12); Pump 30; [K]::Down(0x56); Pump 30; [K]::Up(0x56); [K]::Up(0x12); [K]::Up(0x11)
Pump 3000; Shot "e2e-picker-open"
[K]::Down(0x28); [K]::Up(0x28); Pump 200
[K]::Down(0x0D); [K]::Up(0x0D)
Pump 2500; Shot "e2e-picker-pasted"
$picker = $tb.Text
"picker: want '$want2', got '$picker'" | Out-File -Append "$Out\e2e.txt"
$form.Close()

Get-Content "$Out\e2e.txt" | Write-Host
if ($wheel -ne $want) { throw "the clip wheel did not paste '$want' (got '$wheel')" }
if ($picker -ne $want2) { throw "the picker did not paste '$want2' (got '$picker')" }
