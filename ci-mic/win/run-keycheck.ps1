# Key check at medium integrity (see run-medium.ps1 for why).
param([string]$ParamsFile)
$p = Get-Content -Raw $ParamsFile | ConvertFrom-Json
$ErrorActionPreference = 'Stop'
$td = (Get-Command tauri-driver).Source
Start-Process $td -ArgumentList "--port 4444 --native-driver `"$($p.Driver)`"" -RedirectStandardOutput "$($p.Out)\tauri-driver.log" -RedirectStandardError "$($p.Out)\tauri-driver.err"
foreach ($i in 1..30) { try { Invoke-RestMethod http://127.0.0.1:4444/status -TimeoutSec 2 | Out-Null; break } catch { Start-Sleep 1 } }
Start-Process node -ArgumentList "`"$PSScriptRoot\..\standin-anthropic.mjs`"" -RedirectStandardOutput "$($p.Out)\standin.log" -RedirectStandardError "$($p.Out)\standin.err"
Start-Sleep 2
$env:OUT = $p.Out; $env:APP = $p.App; $env:BUILD_TAG = $p.BuildTag; $env:SCENARIO = $p.Scenario; $env:STANDIN_URL = 'http://127.0.0.1:8799'
node "$PSScriptRoot\..\keycheck.mjs"
