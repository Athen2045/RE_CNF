# Puts the third-party runtime files of redist.psd1 into dist\redist, where pack.ps1 takes them from:
#
#   D3D12\*.dll                    NuGet package Microsoft.Direct3D.D3D12 (the Agility SDK), x64
#   SDL3.dll                       SDL's release on GitHub, x64
#   msvcp140.dll, vcruntime140*    the Visual Studio of this PC (its newest x64 redistributable), so
#                                  the runtime is never older than the compiler larp.exe is built with
#
# Used by .github/workflows/package.yml; works on any PC with Visual Studio's C++ tools. A file that
# is there and has its pinned hash is kept. pack.ps1 checks what this fetched: this script does not.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File dist\fetch-redist.ps1
param([string]$Out = (Join-Path $PSScriptRoot 'redist'))
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
Add-Type -AssemblyName System.IO.Compression.FileSystem

$files = (Import-PowerShellDataFile -LiteralPath (Join-Path $PSScriptRoot 'redist.psd1')).Files
$tmp = Join-Path ([IO.Path]::GetTempPath()) "re-larp-redist-$PID"
New-Item -ItemType Directory -Force $tmp, $Out | Out-Null
$archives = @{}
try {
    foreach ($f in $files) {
        $dest = Join-Path $Out $f.Path
        if ((Test-Path -LiteralPath $dest) -and
            (Get-FileHash -Algorithm SHA256 -LiteralPath $dest).Hash -eq $f.Sha256) {
            Write-Host "kept:    $($f.Path)"
            continue
        }
        New-Item -ItemType Directory -Force (Split-Path -Parent $dest) | Out-Null
        if ($f.Url) {
            if (-not $archives[$f.Url]) {
                $zip = Join-Path $tmp "$($archives.Count).zip"
                Invoke-WebRequest -UseBasicParsing -Uri $f.Url -OutFile $zip
                $archives[$f.Url] = $zip
            }
            $a = [IO.Compression.ZipFile]::OpenRead($archives[$f.Url])
            try {
                $entry = $a.GetEntry($f.Entry)
                if (-not $entry) { throw "$($f.Url) has no $($f.Entry)" }
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $dest, $true)
            } finally { $a.Dispose() }
            Write-Host "fetched: $($f.Path) ($($f.Version))"
        } else {
            # <Visual Studio>\VC\Redist\MSVC\<version>\x64\Microsoft.VC<n>.CRT\<file>
            $found = @("$env:ProgramFiles", "${env:ProgramFiles(x86)}" | ForEach-Object {
                    Get-Item "$_\Microsoft Visual Studio\*\*\VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT\$($f.Path)" -ErrorAction SilentlyContinue
                } | Sort-Object { $_.VersionInfo.FileVersionRaw } -Descending)
            if (-not $found.Count) { throw "no $($f.Path) in a Visual Studio of this PC: install its C++ tools" }
            Copy-Item -LiteralPath $found[0].FullName -Destination $dest -Force
            Write-Host "copied:  $($f.Path) ($($found[0].VersionInfo.FileVersion)) from $($found[0].FullName)"
        }
    }
} finally { Remove-Item -LiteralPath $tmp -Recurse -Force }
