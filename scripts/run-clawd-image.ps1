param(
    [string]$SdUrl = "http://127.0.0.1:8188",
    [string]$RunnerBaseUrl = "http://127.0.0.1:8081",
    [ValidateRange(1,65535)][int]$Port = 8080,
    [ValidateRange(10,3600)][int]$TimeoutSeconds = 900
)
$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
$env:CLAW_IMAGE_ENABLED = "1"
$env:CLAW_SD_URL = $SdUrl
$env:CLAW_IMAGE_OUTPUT_DIR = Join-Path $RepoRoot "data\images"
$env:CLAW_IMAGE_TIMEOUT_SECONDS = "$TimeoutSeconds"
Push-Location $RepoRoot
try {
    & (Join-Path $PSScriptRoot "run-clawd.ps1") -RunnerBaseUrl $RunnerBaseUrl -Port $Port
    if ($LASTEXITCODE -ne 0) { throw "clawd exited with status $LASTEXITCODE" }
} finally { Pop-Location }
