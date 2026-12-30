# THROWAWAY #1420 sound test (test branch only, never merged).
# Reads the sound settings, runs the probe (sweeps out loud on the default speakers, recorded
# on the default microphone), reads the settings again and compares. It changes no setting:
# every call below only reads (Get-*, IMMDeviceEnumerator.GetDefaultAudioEndpoint,
# IAudioEndpointVolume.GetMasterVolumeLevelScalar / GetMute). Results stay in -OutDir.
#   -SnapshotOnly : print the current devices and volume, play nothing.
param(
  [string]$Exe = "$PSScriptRoot\target\release\probe-1420.exe",
  [string]$OutDir = "$env:TEMP\edytlab-probe-1420\out",
  [switch]$SnapshotOnly
)
$ErrorActionPreference = 'Stop'

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class SoundRead {
  [ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")] class MMDeviceEnumerator {}
  [Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  interface IMMDeviceEnumerator {
    int EnumAudioEndpoints(int dataFlow, int stateMask, out IntPtr devices);
    int GetDefaultAudioEndpoint(int dataFlow, int role, out IMMDevice device);
  }
  [Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  interface IMMDevice {
    int Activate(ref Guid iid, int clsCtx, IntPtr activationParams, [MarshalAs(UnmanagedType.IUnknown)] out object iface);
    int OpenPropertyStore(int access, out IntPtr props);
    int GetId([MarshalAs(UnmanagedType.LPWStr)] out string id);
    int GetState(out int state);
  }
  // The Set* entries are only there to keep the COM vtable order; nothing calls them.
  [Guid("5CDF2C82-841E-4546-9722-0CF74078229A"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  interface IAudioEndpointVolume {
    int RegisterControlChangeNotify(IntPtr n); int UnregisterControlChangeNotify(IntPtr n);
    int GetChannelCount(out int c);
    int SetMasterVolumeLevel(float l, ref Guid g); int SetMasterVolumeLevelScalar(float l, ref Guid g);
    int GetMasterVolumeLevel(out float l); int GetMasterVolumeLevelScalar(out float l);
    int SetChannelVolumeLevel(int c, float l, ref Guid g); int SetChannelVolumeLevelScalar(int c, float l, ref Guid g);
    int GetChannelVolumeLevel(int c, out float l); int GetChannelVolumeLevelScalar(int c, out float l);
    int SetMute(bool m, ref Guid g); int GetMute(out bool m);
  }
  // flow 0 = render (speakers), 1 = capture (mic); role 0 = console, 2 = communications.
  public static string Read(int flow, int role) {
    var en = (IMMDeviceEnumerator)(new MMDeviceEnumerator());
    IMMDevice dev; Marshal.ThrowExceptionForHR(en.GetDefaultAudioEndpoint(flow, role, out dev));
    string id; dev.GetId(out id);
    Guid iid = typeof(IAudioEndpointVolume).GUID; object o;
    Marshal.ThrowExceptionForHR(dev.Activate(ref iid, 23, IntPtr.Zero, out o));
    var vol = (IAudioEndpointVolume)o; float s; bool m;
    vol.GetMasterVolumeLevelScalar(out s); vol.GetMute(out m);
    return id + "|volume=" + Math.Round(s * 100) + "%|mute=" + m;
  }
}
'@

function Snapshot {
  $s = [ordered]@{}
  foreach ($f in @(@{n='speakers';v=0}, @{n='mic';v=1})) {
    foreach ($r in @(@{n='default';v=0}, @{n='communications';v=2})) {
      $s["$($f.n).$($r.n)"] = [SoundRead]::Read($f.v, $r.v)
    }
  }
  # Every audio endpoint's registry properties (formats, enhancements, levels), read only.
  $props = @()
  foreach ($kind in 'Render','Capture') {
    $root = "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\$kind"
    if (Test-Path $root) {
      Get-ChildItem $root -Recurse -ErrorAction SilentlyContinue | ForEach-Object {
        $k = $_
        foreach ($name in $k.GetValueNames()) {
          $v = $k.GetValue($name)
          if ($v -is [byte[]]) { $v = [BitConverter]::ToString($v) }
          $props += "$($k.Name)\$name=$v"
        }
      }
    }
  }
  $s['endpoint_properties_count'] = $props.Count
  $s['endpoint_properties'] = $props
  # Microphone privacy switches (the values, not Windows' own usage timestamps).
  foreach ($k in 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone',
                 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone\NonPackaged',
                 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone') {
    $s["consent:$k"] = (Get-ItemProperty -Path $k -Name Value -ErrorAction SilentlyContinue).Value
  }
  [pscustomobject]$s
}

New-Item -ItemType Directory -Force $OutDir | Out-Null
$before = Snapshot
"Speakers: $($before.'speakers.default')"
"Mic:      $($before.'mic.default')"
if ($SnapshotOnly) { return }

$before | ConvertTo-Json -Depth 4 | Set-Content "$OutDir\settings-before.json"
& $Exe reopen 30 | Tee-Object "$OutDir\reopen.jsonl"
& $Exe persist   | Tee-Object "$OutDir\persist.jsonl"
$after = Snapshot
$after | ConvertTo-Json -Depth 4 | Set-Content "$OutDir\settings-after.json"

$diff = @()
foreach ($p in $before.PSObject.Properties.Name) {
  if ($p -eq 'endpoint_properties') {
    $d = Compare-Object @($before.$p) @($after.$p)
    foreach ($x in $d) { $diff += "$($x.SideIndicator) $($x.InputObject)" }
  } elseif ("$($before.$p)" -ne "$($after.$p)") { $diff += "$p : '$($before.$p)' -> '$($after.$p)'" }
}
if ($diff.Count -eq 0) { "SETTINGS UNCHANGED ($($before.endpoint_properties_count) endpoint properties, defaults, volume and mute compared)" | Tee-Object "$OutDir\settings-diff.txt" }
else { "SETTINGS DIFFER:" | Tee-Object "$OutDir\settings-diff.txt"; $diff | Tee-Object -Append "$OutDir\settings-diff.txt" }
