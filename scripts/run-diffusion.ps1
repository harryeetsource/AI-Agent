param(
    [Parameter(Mandatory=$true)][string]$DiffusionModel,
    [Parameter(Mandatory=$true)][string]$TextEncoder,
    [Parameter(Mandatory=$true)][string]$Vae,
    [string]$VisionProjector = "",
    [string]$ServerPath = "",
    [ValidateRange(1,65535)][int]$Port = 8188,
    [string]$Backend = "",
    [ValidateRange(0.0,20.0)][double]$CfgScale = 6.0,
    [string]$Sampler = "euler",
    [switch]$NoCpuOffload
)
$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
if (-not $ServerPath) { $ServerPath = Join-Path $RepoRoot "runners\diffusion\sd-server.exe" }
$ServerPath = (Resolve-Path -LiteralPath $ServerPath).Path
$DiffusionModel = (Resolve-Path -LiteralPath $DiffusionModel).Path
$TextEncoder = (Resolve-Path -LiteralPath $TextEncoder).Path
$Vae = (Resolve-Path -LiteralPath $Vae).Path
$arguments = @(
    "--listen-ip", "127.0.0.1", "--listen-port", "$Port",
    "--diffusion-model", $DiffusionModel,
    "--llm", $TextEncoder, "--vae", $Vae,
    "--cfg-scale", $CfgScale.ToString([System.Globalization.CultureInfo]::InvariantCulture),
    "--sampling-method", $Sampler, "--max-pending-jobs", "1"
)
if ($VisionProjector) { $arguments += @("--llm_vision",(Resolve-Path -LiteralPath $VisionProjector).Path) }
if ($Backend) { $arguments += @("--backend", $Backend) }
if (-not $NoCpuOffload) { $arguments += "--offload-to-cpu" }
Write-Host "Starting native diffusion server: http://127.0.0.1:$Port"
& $ServerPath @arguments
if ($LASTEXITCODE -ne 0) { throw "sd-server exited with status $LASTEXITCODE" }
