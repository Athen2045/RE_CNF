# Builds RE:LARP and lays it out as a release package, the way upstream CNF larp ships its own
# (context.md, "RELEASE PACKAGE"):
#
#   <Name>\BUILD.txt, README.txt, configure.cmd, series-x.cmd, series-s.cmd, options.ini, bindings.ini
#   <Name>\bin\larp.exe, shader-replace\, D3D12\, SDL3.dll, MSVC runtime, configure/launch/options/libraries.ps1
#
# Steps:
#   1. The tree must be committed (-AllowDirty packs anyway; BUILD.txt then says how many files differ).
#   2. cargo build --release -p larp (-NoBuild uses what target\release holds).
#   3. A clean copy is assembled in target\package\<Name> (only program files: nothing of the game).
#   4. -Zip: that copy is zipped to target\package\<Name>-<version>-<commit>.zip, the file to publish.
#   5. The copy is installed into -Out (default <Documents>\My Games\RE-LARP), the folder that is played
#      from: the package's own files there are replaced, and everything a run made or the user set is
#      kept (cache\, data\, logs\, mods\, bin\dlss, bin\streamline, bin\fsr, options.ini,
#      bindings.ini). -NoInstall skips this step.
#   6. -From <old play folder>: the package's own update step instead (README.txt, "To update"). The
#      package goes into -Out, which must be a new or empty folder, and the old folder's data\,
#      cache\, bin\dlss, bin\streamline and bin\fsr are moved over, so saves stay and nothing is
#      translated, compiled or downloaded again. options.ini comes fresh with the package:
#      configure.cmd sets it again. The old folder keeps the rest (its logs, options.ini) and can be
#      deleted by hand once the new one runs.
#
# The play folder fills with game-derived data (caches, saves, logs), so it may never be inside this
# repository (rule #1). Nor is a folder of another build (upstream's) written over or moved out of
# without -Force: upstream's AppData\Local\CNF-Larp is read only to this project.
#
# Not under AppData: run from a packaged (MSIX) app, such as the Claude desktop app, Windows redirects
# writes under %LOCALAPPDATA% and %APPDATA% into that app's private LocalCache, where Explorer and the
# player never see them. -Out and -From under AppData are therefore refused unless -Force.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File dist\pack.ps1
#   powershell -NoProfile -ExecutionPolicy Bypass -File dist\pack.ps1 -Zip -NoInstall
#   powershell -NoProfile -ExecutionPolicy Bypass -File dist\pack.ps1 -Out D:\Test\RE-LARP -RedistDir C:\path\to\redist
#   powershell -NoProfile -ExecutionPolicy Bypass -File dist\pack.ps1 -Out "<Documents>\My Games\RE-LARP-new" -From "<Documents>\My Games\RE-LARP"
param(
    [string]$Out = (Join-Path ([Environment]::GetFolderPath('MyDocuments')) 'My Games\RE-LARP'),
    [string]$From = '',
    [string]$Name = 'RE-LARP',
    [string]$RedistDir = '',
    [switch]$Zip,
    [switch]$NoBuild,
    [switch]$NoInstall,
    [switch]$AllowDirty,
    [switch]$Force
)
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
$repo = Split-Path -Parent $here
if (-not (Test-Path -LiteralPath (Join-Path $repo '.larp-root'))) { throw "$repo is not the RE:LARP source tree (no .larp-root)" }
if (-not $RedistDir) { $RedistDir = Join-Path $here 'redist' }
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repo 'target' }

function Get-FullPath([string]$Path) { [IO.Path]::GetFullPath($Path).TrimEnd('\') }
function Test-Under([string]$Path, [string]$Root) {
    $p = (Get-FullPath $Path) + '\'
    $r = (Get-FullPath $Root) + '\'
    $p.StartsWith($r, [StringComparison]::OrdinalIgnoreCase)
}

# 1. The tree and its commit.
$dirty = @(git -C $repo status --porcelain).Where({ $_ }).Count
if ($LASTEXITCODE -ne 0) { throw 'git status failed' }
if ($dirty -and -not $AllowDirty) {
    throw "$dirty files differ from the commit: commit them first, or pass -AllowDirty for a test package"
}
$commit = (git -C $repo rev-parse --short HEAD).Trim()
$branch = (git -C $repo rev-parse --abbrev-ref HEAD).Trim()
$version = (Select-String -LiteralPath (Join-Path $repo 'Cargo.toml') -Pattern '^version\s*=\s*"([^"]+)"' |
        Select-Object -First 1).Matches[0].Groups[1].Value
Write-Host "RE:LARP $version, commit $commit on $branch, $dirty files uncommitted"

# The redistributables, checked before anything is built.
$redist = (Import-PowerShellDataFile -LiteralPath (Join-Path $here 'redist.psd1')).Files
$bad = @()
foreach ($f in $redist) {
    $src = Join-Path $RedistDir $f.Path
    if (-not (Test-Path -LiteralPath $src)) { $bad += "missing $($f.Path)"; continue }
    $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $src).Hash.ToLowerInvariant()
    if ($hash -eq $f.Sha256) { continue }
    if ($f.SignedBy) {
        $sig = Get-AuthenticodeSignature -LiteralPath $src
        if ($sig.Status -eq 'Valid' -and $sig.SignerCertificate.Subject -match "(^|, )O=$([regex]::Escape($f.SignedBy))(,|$)") {
            Write-Host "$($f.Path): $((Get-Item -LiteralPath $src).VersionInfo.FileVersion), signed by $($f.SignedBy), in place of $($f.Version)"
            continue
        }
    }
    $bad += "$($f.Path) is not $($f.Version) (SHA-256 $hash)"
}
if ($bad.Count) {
    throw ("redistributables in ${RedistDir}:`n  " + ($bad -join "`n  ") +
        "`nRun dist\fetch-redist.ps1, put the files of dist\redist.psd1 there by hand (same relative paths), or name a folder with -RedistDir.")
}

# 2. The build.
if (-not $NoBuild) {
    Write-Host 'cargo build --release -p larp ...'
    Push-Location $repo
    try {
        & cargo build --release -p larp
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed (exit $LASTEXITCODE)" }
    } finally { Pop-Location }
}
$exe = Join-Path $target 'release\larp.exe'
if (-not (Test-Path -LiteralPath $exe)) { throw "no ${exe}: build first or drop -NoBuild" }

# Every replacement shader compiled (apps/larp/build.rs puts them in target\shader-replace).
$replaceSrc = Join-Path $repo 'shaders\replace'
$replaceBin = Join-Path $target 'shader-replace'
$hlsl = @(Get-ChildItem -LiteralPath $replaceSrc -Filter '*.hlsl' -File)
$lacking = @($hlsl | Where-Object {
        -not (Test-Path -LiteralPath (Join-Path $replaceBin ($_.Name -replace '\.hlsl$', '.dxil')))
    } | ForEach-Object { $_.Name })
if ($lacking.Count) { throw "not compiled into ${replaceBin}: $($lacking -join ', ')" }

# 3. The clean copy.
$stage = Join-Path $target "package\$Name"
if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
$stageBin = Join-Path $stage 'bin'
New-Item -ItemType Directory -Force (Join-Path $stageBin 'shader-replace'), (Join-Path $stageBin 'D3D12') | Out-Null

Copy-Item -Path (Join-Path $here 'package\*') -Destination $stage -Recurse -Force
Copy-Item -LiteralPath $exe -Destination $stageBin
foreach ($h in $hlsl) {
    Copy-Item -LiteralPath (Join-Path $replaceBin ($h.Name -replace '\.hlsl$', '.dxil')) -Destination (Join-Path $stageBin 'shader-replace')
}
Get-ChildItem -LiteralPath $replaceSrc -File | Where-Object { $_.Extension -in '.views', '.interface' } |
    Copy-Item -Destination (Join-Path $stageBin 'shader-replace')
foreach ($f in $redist) { Copy-Item -LiteralPath (Join-Path $RedistDir $f.Path) -Destination (Join-Path $stageBin $f.Path) }

$built = (Get-Item -LiteralPath $exe).LastWriteTime.ToString('yyyy-MM-dd HH:mm:ss')
$packed = (Get-Date).ToString('yyyy-MM-dd HH:mm:ss')
"RE:LARP $($version): larp.exe built $built; checkout at commit $commit ($branch) with $dirty uncommitted files when packed $packed (built and packed on Windows)" |
    Set-Content -LiteralPath (Join-Path $stage 'BUILD.txt') -Encoding ASCII

# What a package may never hold.
$forbidden = @(Get-ChildItem -LiteralPath $stage -Recurse -Force | Where-Object {
        $_.Name -in 'dlss', 'streamline', 'fsr', 'cache', 'data', 'logs', 'context.md', 'agents.md', 'tasks.md' -or
        $_.Extension -in '.rpf', '.xvd', '.log', '.bin'
    })
if ($forbidden.Count) { throw "the package holds what it may not: $($forbidden.FullName -join ', ')" }
if ((Get-Content -LiteralPath (Join-Path $stage 'options.ini')) -notcontains 'licenses = none') {
    throw 'options.ini of the package must say licenses = none'
}
$dxil = @(Get-ChildItem -LiteralPath (Join-Path $stageBin 'shader-replace') -Filter '*.dxil').Count
$files = @(Get-ChildItem -LiteralPath $stage -Recurse -File).Count
Write-Host "package: $stage ($files files, $dxil replacement shaders)"

# 4. The zip.
if ($Zip) {
    $zipPath = Join-Path $target "package\$Name-$version-$commit$(if ($dirty) { '-dirty' }).zip"
    if (Test-Path -LiteralPath $zipPath) { Remove-Item -LiteralPath $zipPath }
    Compress-Archive -LiteralPath $stage -DestinationPath $zipPath
    Write-Host "zip:     $zipPath"
}

# 5. The play folder.
if ($NoInstall) { return }
foreach ($p in @($Out) + @(if ($From) { $From })) {
    if (((Test-Under $p $env:LOCALAPPDATA) -or (Test-Under $p $env:APPDATA)) -and -not $Force) {
        throw "$p is under AppData, which a packaged app's writes are redirected away from; use another folder, or -Force"
    }
}
if (Test-Under $Out $repo) { throw "$Out is inside the source tree: the play folder fills with game data (rule #1)" }
$outBuild = Join-Path $Out 'BUILD.txt'
if ((Test-Path -LiteralPath $outBuild) -and -not (Select-String -LiteralPath $outBuild -Pattern 'RE:LARP' -Quiet) -and -not $Force) {
    throw "$Out holds another build's package (its BUILD.txt is not RE:LARP's); name another -Out, or -Force"
}
# 6. The update step's checks, before anything is written.
$carried = 'data', 'cache', 'bin\dlss', 'bin\streamline', 'bin\fsr'
if ($From) {
    if (-not (Test-Path -LiteralPath $From -PathType Container)) { throw "-From: no folder $From" }
    if ((Get-FullPath $From) -eq (Get-FullPath $Out)) { throw '-From and -Out are the same folder: drop -From to update in place' }
    $fromBuild = Join-Path $From 'BUILD.txt'
    if (-not ((Test-Path -LiteralPath $fromBuild) -and (Select-String -LiteralPath $fromBuild -Pattern 'RE:LARP' -Quiet)) -and -not $Force) {
        throw "-From: $From is not an RE:LARP play folder (its BUILD.txt is not RE:LARP's); upstream's folders are read only, copy from them by hand"
    }
    if ((Test-Path -LiteralPath $Out) -and @(Get-ChildItem -LiteralPath $Out -Force).Count) {
        throw "-From needs a new or empty -Out, and $Out holds files"
    }
    if ([IO.Path]::GetPathRoot((Get-FullPath $From)) -ne [IO.Path]::GetPathRoot((Get-FullPath $Out))) {
        throw "-From and -Out must be on one drive, so the caches are moved and not copied"
    }
}
$outBin = Join-Path $Out 'bin'
New-Item -ItemType Directory -Force $outBin | Out-Null
# The package's own files are replaced; shader-replace\ and D3D12\ are replaced whole, so a
# replacement removed from the source is gone here too.
foreach ($d in 'shader-replace', 'D3D12') {
    $p = Join-Path $outBin $d
    if (Test-Path -LiteralPath $p) { Remove-Item -LiteralPath $p -Recurse -Force }
}
foreach ($item in Get-ChildItem -LiteralPath $stage -Force) {
    if ($item.Name -in 'options.ini', 'bindings.ini') {
        $dest = Join-Path $Out $item.Name
        if (-not (Test-Path -LiteralPath $dest)) { Copy-Item -LiteralPath $item.FullName -Destination $dest }
        continue
    }
    Copy-Item -LiteralPath $item.FullName -Destination $Out -Recurse -Force
}
if (-not $From) {
    Write-Host "play folder: $Out (cache\, data\, logs\, vendor libraries, options.ini and bindings.ini kept)"
    return
}
foreach ($c in $carried) {
    $src = Join-Path $From $c
    if (-not (Test-Path -LiteralPath $src)) { continue }
    Move-Item -LiteralPath $src -Destination (Join-Path $Out $c)
    Write-Host "moved:   $c"
}
Write-Host "play folder: $Out, updated from $From (data\, cache\ and vendor libraries moved over)"
Write-Host 'options.ini is the package''s: run configure.cmd there to set the game folder and size again.'
