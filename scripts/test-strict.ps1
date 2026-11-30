$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    $env:CARGO_TARGET_DIR = Join-Path (Get-Location) '.local\strict-target'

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
