# Stage only the x64 redistributables. Never execute package installation scripts.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
Add-Type -AssemblyName System.IO.Compression.FileSystem
$destination = Join-Path $PSScriptRoot '../src-tauri/gpu-runtime'
$cache = Join-Path ([System.IO.Path]::GetTempPath()) 'Compositor-NuGet'
[System.IO.Directory]::CreateDirectory($cache) | Out-Null

function Get-CompositorDigest {
    param([string]$Path)
    $stream = [System.IO.File]::OpenRead($Path)
    $hash = [System.Security.Cryptography.SHA256]::Create()
    try {
        return [System.BitConverter]::ToString($hash.ComputeHash($stream)).Replace('-', '')
    } finally {
        $hash.Dispose()
        $stream.Dispose()
    }
}

function Copy-CompositorRuntime {
    param([string]$Id, [string]$Version, [string]$Digest, [string[]]$Entries)
    $name = $Id.ToLowerInvariant()
    $file = "$name.$Version.nupkg"
    $path = Join-Path $cache $file
    if (!(Test-Path -LiteralPath $path) -or (Get-CompositorDigest -Path $path) -ne $Digest) {
        Invoke-WebRequest "https://api.nuget.org/v3-flatcontainer/$name/$Version/$file" -UseBasicParsing -OutFile $path
    }
    if ((Get-CompositorDigest -Path $path) -ne $Digest) {
        throw "Unexpected SHA256 for $file"
    }
    $zip = [System.IO.Compression.ZipFile]::OpenRead($path)
    try {
        foreach ($item in $Entries) {
            $entry = $zip.GetEntry($item)
            if (!$entry) { throw "Missing $item in $file" }
            $output = $entry.Name
            if ($output -notlike '*.dll') { $output = "$Id.$output" }
            [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $destination $output), $true)
        }
    } finally { $zip.Dispose() }
}

Copy-CompositorRuntime -Id Microsoft.ML.OnnxRuntime.DirectML -Version '1.24.4' `
    -Digest '57e9f11b73437bef7a309496135d4c1f96b1a8e9ddba60013fa27bfc1d788681' `
    -Entries @('runtimes/win-x64/native/onnxruntime.dll', 'LICENSE', 'ThirdPartyNotices.txt')
Copy-CompositorRuntime -Id Microsoft.AI.DirectML -Version '1.15.4' `
    -Digest '4e7cb7ddce8cf837a7a75dc029209b520ca0101470fcdf275c1f49736a3615b9' `
    -Entries @('bin/x64-win/DirectML.dll', 'LICENSE.txt', 'LICENSE-CODE.txt', 'ThirdPartyNotices.txt')
