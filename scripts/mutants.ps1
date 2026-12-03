# Mutation testing for the logic that can be tested without a running window.
# A surviving mutant here means a missing behavioral test, not an untestable
# UI state; see .cargo/mutants.toml for the documented exceptions.
$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    if (-not (Get-Command cargo-mutants -ErrorAction SilentlyContinue)) {
        throw 'cargo-mutants is not installed. Run: cargo install cargo-mutants --locked'
    }

    # Core runs in a scratch copy and can use every CPU. gitignore=true keeps
    # .local build trees out of that copy.
    cargo mutants -p vice-core --gitignore=true -j 4
    if ($LASTEXITCODE -ne 0 -and $LASTEXITCODE -ne 2) { exit $LASTEXITCODE }

    # App tests reuse the strict build directory. In-place runs rewrite one
    # source file at a time, so they are serial by design.
    $env:CARGO_TARGET_DIR = Join-Path (Get-Location) '.local\strict-target'
    cargo mutants -p vice-app `
        -f 'crates/vice-app/src/hashgen.rs' `
        -f 'crates/vice-app/src/checksum.rs' `
        -f 'crates/vice-app/src/search.rs' `
        -f 'crates/vice-app/src/recovery.rs' `
        -f 'crates/vice-app/src/style.rs' `
        -f 'crates/vice-app/src/motion.rs' `
        -f 'crates/vice-app/src/texture.rs' `
        -f 'crates/vice-app/src/editor/completion.rs' `
        -f 'crates/vice-app/src/i18n.rs' `
        --in-place --timeout 300
    exit $LASTEXITCODE
}
finally {
    Pop-Location
}
