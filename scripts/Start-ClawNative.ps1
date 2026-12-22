#requires -Version 7.0
param(
    [string]$LanguageModel = "",
    [string]$DiffusionModel = "",
    [string]$TextEncoder = "",
    [string]$Vae = "",
    [string]$VisionProjector = "",
    [string]$LanguageVisionProjector = "",
    [switch]$ImagesOnly,
    [string]$LlamaServer = "",
    [string]$SdServer = "",
    [ValidateRange(0,999)][int]$LlamaGpuLayers = 0,
    [ValidateRange(512,131072)][int]$Context = 8192,
    [ValidateRange(1,65535)][int]$ClawdPort = 8080,
    [ValidateRange(1,65535)][int]$LlamaPort = 8081,
    [ValidateRange(1,65535)][int]$SdPort = 8188,
    [string]$SdBackend = "",
    [ValidateRange(10,3600)][int]$ImageTimeoutSeconds = 900
)
$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
if (-not $LlamaServer) { $LlamaServer = Join-Path $Root "runners\llama\llama-server.exe" }
if (-not $SdServer) { $SdServer = Join-Path $Root "runners\diffusion\sd-server.exe" }
$Clawd = Join-Path $Root "target\release\clawd.exe"
$ModelDir = Join-Path $Root "data\models\diffusion"
if (-not $DiffusionModel) { $DiffusionModel = Join-Path $ModelDir "qwen-image-2.1-step90000-Q6_K.gguf" }
if (-not $TextEncoder) { $TextEncoder = Join-Path $ModelDir "Qwen3VL-8B-Instruct-Q4_K_M.gguf" }
if (-not $Vae) { $Vae = Join-Path $ModelDir "qwen_image_2.1_vae_bf16.safetensors" }
if (-not $VisionProjector) { $VisionProjector = Join-Path $ModelDir "mmproj-Qwen3VL-8B-Instruct-F16.gguf" }
$ports = @($ClawdPort, $SdPort)
if (-not $ImagesOnly) { $ports += $LlamaPort }
if (@($ports | Select-Object -Unique).Count -ne $ports.Count) { throw "Use distinct ports." }
$DiffusionModel = (Resolve-Path -LiteralPath $DiffusionModel).Path
$TextEncoder = (Resolve-Path -LiteralPath $TextEncoder).Path
$Vae = (Resolve-Path -LiteralPath $Vae).Path
$VisionProjector = (Resolve-Path -LiteralPath $VisionProjector).Path
$VisionEnabled = "0"
if (-not $ImagesOnly) {
    if (-not $LanguageModel) { $LanguageModel = $TextEncoder }
    $LanguageModel = (Resolve-Path -LiteralPath $LanguageModel).Path
    $LlamaServer = (Resolve-Path -LiteralPath $LlamaServer).Path
    if (-not $LanguageVisionProjector -and $LanguageModel -eq $TextEncoder) { $LanguageVisionProjector = $VisionProjector }
    if ($LanguageVisionProjector) {
        $LanguageVisionProjector = (Resolve-Path -LiteralPath $LanguageVisionProjector).Path
        $VisionEnabled = "1"
    }
}
$SdServer = (Resolve-Path -LiteralPath $SdServer).Path
$Clawd = (Resolve-Path -LiteralPath $Clawd).Path
$children = [System.Collections.Generic.List[System.Diagnostics.Process]]::new()

function Assert-PortFree([int]$Port) {
    $listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback,$Port)
    try { $listener.Start() } catch { throw "Port $Port is unavailable; stop the existing service or choose another port." }
    finally { $listener.Stop() }
}
function Start-OwnedProcess([string]$File,[string[]]$Arguments,[hashtable]$Environment = @{}) {
    $psi = [System.Diagnostics.ProcessStartInfo]::new()
    $psi.FileName = $File
    $psi.WorkingDirectory = $Root
    $psi.UseShellExecute = $false
    foreach ($arg in $Arguments) { $psi.ArgumentList.Add($arg) }
    foreach ($key in $Environment.Keys) { $psi.Environment[$key] = [string]$Environment[$key] }
    $process = [System.Diagnostics.Process]::Start($psi)
    if ($null -eq $process) { throw "Failed to start $File" }
    $children.Add($process)
    return $process
}
function Wait-Ready([System.Diagnostics.Process]$Process,[string]$Url) {
    $deadline = [DateTime]::UtcNow.AddMinutes(5)
    while ([DateTime]::UtcNow -lt $deadline) {
        if ($Process.HasExited) { throw "Process exited before readiness (exit $($Process.ExitCode)): $Url" }
        try {
            $null = Invoke-RestMethod -Uri $Url -TimeoutSec 3 -NoProxy
            return
        } catch { Start-Sleep -Milliseconds 700 }
    }
    throw "Timed out waiting for $Url"
}

foreach ($port in $ports) { Assert-PortFree $port }
try {
    $llama = $null
    if (-not $ImagesOnly) {
        Write-Host "Starting llama.cpp with $LlamaGpuLayers GPU layers (0 reserves VRAM for images)."
        $llamaArgs = @("-m",$LanguageModel,"--host","127.0.0.1","--port","$LlamaPort","-c","$Context","-ngl","$LlamaGpuLayers","--alias","local","--jinja")
        if ($LanguageVisionProjector) {
            $llamaArgs += @("--mmproj",$LanguageVisionProjector)
            if ($LlamaGpuLayers -eq 0) { $llamaArgs += "--no-mmproj-offload" }
        }
        $llama = Start-OwnedProcess $LlamaServer $llamaArgs
        Wait-Ready $llama "http://127.0.0.1:$LlamaPort/health"
    }
    $sdArgs = @("--listen-ip","127.0.0.1","--listen-port","$SdPort","--diffusion-model",$DiffusionModel,
        "--llm",$TextEncoder,"--llm_vision",$VisionProjector,"--vae",$Vae,"--cfg-scale","6.0","--sampling-method","euler",
        "--offload-to-cpu","--max-pending-jobs","1")
    if ($SdBackend) { $sdArgs += @("--backend",$SdBackend) }
    $sd = Start-OwnedProcess $SdServer $sdArgs
    Wait-Ready $sd "http://127.0.0.1:$SdPort/sdcpp/v1/capabilities"
    $daemon = Start-OwnedProcess $Clawd @() @{
        CLAW_IMAGE_ENABLED="1"; CLAW_VISION_ENABLED=$VisionEnabled; CLAW_IMAGES_ONLY=[string][int][bool]$ImagesOnly; CLAW_SD_URL="http://127.0.0.1:$SdPort"
        CLAW_IMAGE_OUTPUT_DIR=(Join-Path $Root "data\images"); CLAW_IMAGE_TIMEOUT_SECONDS="$ImageTimeoutSeconds"
        CLAWD_HOST="127.0.0.1"; CLAWD_PORT="$ClawdPort"
        CLAW_RUNNER_BASE_URL="http://127.0.0.1:$LlamaPort"; CLAW_RUNNER_MESSAGES_PATH="/v1/messages"
    }
    Wait-Ready $daemon "http://127.0.0.1:$ClawdPort/health"
    Write-Host "Claw ready: http://127.0.0.1:$ClawdPort (Ctrl+C stops all owned processes)"
    while (-not $daemon.HasExited) {
        if (($null -ne $llama -and $llama.HasExited) -or $sd.HasExited) { throw "An inference backend exited." }
        Start-Sleep -Seconds 1
    }
    if ($daemon.ExitCode -ne 0) { throw "Claw exited with status $($daemon.ExitCode)" }
} finally {
    for ($i = $children.Count - 1; $i -ge 0; $i--) {
        $child = $children[$i]
        try { if (-not $child.HasExited) { $child.Kill($true); $child.WaitForExit(5000) | Out-Null } }
        catch { Write-Warning "Unable to stop child: $_" }
        finally { $child.Dispose() }
    }
}
