$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    $env:CARGO_TARGET_DIR = Join-Path (Get-Location) '.local\strict-target'
    # Keep test scratch files (including the multi-gigabyte sparse hex fixture)
    # beside the build tree instead of on the system drive.
    $env:TEMP = Join-Path (Get-Location) '.local\tmp'
    $env:TMP = $env:TEMP
    New-Item -ItemType Directory -Force $env:TEMP | Out-Null

    cargo fmt --all -- --check
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    cargo test --workspace --all-features --locked -- --include-ignored
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    cargo build --release --locked -p vice-app
    exit $LASTEXITCODE
}
finally {
    Pop-Location
}
