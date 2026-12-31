# Runs tauri-driver and the checks at medium integrity (a normal, non-admin token).
# WebView2 150+ ignores msedgedriver's debugging-port argument in an elevated app,
# and GitHub's Windows runners run as admin: tauri-apps/wry#1782.
param([string]$ParamsFile)
# Paths come in a file: gsudo splits arguments that hold spaces ("Program Files").
$p = Get-Content -Raw $ParamsFile | ConvertFrom-Json
$Out = $p.Out; $Driver = $p.Driver; $App = $p.App; $Fixtures = $p.Fixtures
$ErrorActionPreference = 'Stop'
$id = [Security.Principal.WindowsIdentity]::GetCurrent()
$admin = (New-Object Security.Principal.WindowsPrincipal $id).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
"running as $($id.Name), elevated: $admin"
$td = (Get-Command tauri-driver).Source
Start-Process $td -ArgumentList "--port 4444 --native-driver `"$Driver`"" -RedirectStandardOutput "$Out\tauri-driver.log" -RedirectStandardError "$Out\tauri-driver.err"
$up = $false; foreach ($i in 1..30) { try { Invoke-RestMethod http://127.0.0.1:4444/status -TimeoutSec 2 | Out-Null; $up = $true; break } catch { Start-Sleep 1 } }
"tauri-driver answering: $up"
$env:HOST = 'windows'; $env:OUT = $Out; $env:APP = $App; $env:FIXTURES = $Fixtures; $env:PYTHON = 'python'
$env:MCP_COMMAND = $p.McpCommand; $env:MCP_SCRIPT = $p.McpScript; $env:BUILD_TAG = $p.BuildTag; $env:RELEASE = '1'
# The free stand-in for Anthropic's API (no paid calls), for the chat check.
Start-Process node -ArgumentList "`"$PSScriptRoot\..\standin-anthropic.mjs`"" -RedirectStandardOutput "$Out\standin.log" -RedirectStandardError "$Out\standin.err"
Start-Sleep 2
$env:STANDIN_URL = 'http://127.0.0.1:8799'
node "$PSScriptRoot\..\run.mjs"
exit $LASTEXITCODE
