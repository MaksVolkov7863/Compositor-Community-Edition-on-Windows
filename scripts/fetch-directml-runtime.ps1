<#
.SYNOPSIS
    Downloads the official Microsoft.ML.OnnxRuntime.DirectML NuGet package and extracts
    onnxruntime.dll + DirectML.dll beside Compositor binaries for GPU-accelerated ONNX Vision AI.
.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts\fetch-directml-runtime.ps1 -OutDir dist\Compositor-Portable-Windows-x64
#>
param(
    [string]$OutDir = "target\release",
    [string]$OrtVersion = "1.20.1"
)

$ErrorActionPreference = "Stop"
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) "compositor-directml-nuget-$OrtVersion"
if (Test-Path $tmp) { Remove-Item -Recurse -Force $tmp }
New-Item -ItemType Directory -Force -Path $tmp | Out-Null

$nupkg = Join-Path $tmp "ort-dml.zip"
$url = "https://www.nuget.org/api/v2/package/Microsoft.ML.OnnxRuntime.DirectML/$OrtVersion"
Write-Host "Downloading Microsoft.ML.OnnxRuntime.DirectML $OrtVersion..."
Invoke-WebRequest -Uri $url -OutFile $nupkg

$extract = Join-Path $tmp "pkg"
Expand-Archive -Path $nupkg -DestinationPath $extract -Force

$nativeDir = Join-Path $extract "runtimes\win-x64\native"
$ortDll = Join-Path $nativeDir "onnxruntime.dll"
if (-not (Test-Path $ortDll)) {
    throw "onnxruntime.dll not found in extracted NuGet package at $nativeDir"
}

Copy-Item -Path $ortDll -Destination (Join-Path $OutDir "onnxruntime.dll") -Force
$dmlDll = Join-Path $nativeDir "DirectML.dll"
if (Test-Path $dmlDll) {
    Copy-Item -Path $dmlDll -Destination (Join-Path $OutDir "DirectML.dll") -Force
}

Write-Host "Extracted DirectML runtime DLLs to $OutDir:"
Get-ChildItem $OutDir -Filter "*.dll" | Select-Object Name, @{N='SizeMB';E={[math]::Round($_.Length/1MB,2)}} | Format-Table -AutoSize
Remove-Item -Recurse -Force $tmp
