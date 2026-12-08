# Runs the same checks as CI (.github/workflows/ci.yml) on this machine.
# Use it before you push to Development, and before you open a PR into main.
#
#   .\.github\scripts\check.ps1                 # hygiene, fmt, build, test, clippy
#   .\.github\scripts\check.ps1 -Quick          # hygiene and fmt only (seconds)
#   .\.github\scripts\check.ps1 -Diag           # also the diagnostics build (as for PRs into main)
#   .\.github\scripts\check.ps1 -Base main      # compare fmt against another revision
#
# Exits on the first failing step.

param(
    [string]$Base = "origin/Development",
    [switch]$Quick,
    [switch]$Diag
)

# Not "Stop": Windows PowerShell 5.1 turns cargo's progress lines on stderr
# into terminating errors when output is redirected. Each step's exit code is
# checked instead.
$ErrorActionPreference = "Continue"
Set-Location (git rev-parse --show-toplevel)

function Invoke-Step([string]$Name, [scriptblock]$Body) {
    Write-Host "`n== $Name" -ForegroundColor Cyan
    & $Body
    if ($LASTEXITCODE -ne 0) {
        Write-Host "FAILED: $Name" -ForegroundColor Red
        exit $LASTEXITCODE
    }
}

Invoke-Step "Repo hygiene" { python .github/scripts/repo_hygiene.py }
Invoke-Step "rustfmt (no new diffs vs $Base)" { python .github/scripts/fmt_ratchet.py --base $Base }
if ($Quick) { Write-Host "`nQuick checks passed." -ForegroundColor Green; exit 0 }

Invoke-Step "Build (release)" { cargo build --release -p larp --locked }
Invoke-Step "Test" { cargo test --workspace --release --locked }
Invoke-Step "Clippy (no new warnings)" { python .github/scripts/clippy_ratchet.py -- --workspace --release --all-targets --locked }
if ($Diag) {
    Invoke-Step "Build (diag + diagnostics)" { cargo build --profile diag -p larp --features diagnostics --locked }
}

Write-Host "`nAll checks passed." -ForegroundColor Green
