param(
    [string]$ModelPath = ".\data\models\model.gguf",
    [string]$ServerPath = ".\runners\llama\llama-server.exe",
    [Alias("Host")][string]$BindHost = "127.0.0.1",
    [int]$Port = 8081,
    [int]$Context = 8192,
    [int]$Threads = 0,
    [int]$GpuLayers = -1
)

$ErrorActionPreference = "Stop"

if (-not (Test-Path $ServerPath)) {
    throw "llama server binary not found: $ServerPath"
}

if (-not (Test-Path $ModelPath)) {
    throw "GGUF model not found: $ModelPath"
}

$arguments = @(
    "-m", $ModelPath,
    "--host", $BindHost,
    "--port", $Port,
    "-c", $Context
)

if ($Threads -gt 0) {
    $arguments += @("-t", $Threads)
}

if ($GpuLayers -ge 0) {
    $arguments += @("-ngl", "$GpuLayers")
}

Write-Host "Starting llama.cpp server..."
Write-Host "Binary: $ServerPath"
Write-Host "Model : $ModelPath"
Write-Host "URL   : http://${BindHost}:$Port"

& $ServerPath @arguments
