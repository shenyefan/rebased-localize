$ErrorActionPreference = 'Stop'
Push-Location (Split-Path $PSScriptRoot -Parent)
try {
    $runeRevision = '86c9e3dfa3f930455ac4ecea2ae1ee7f7da1fe90'
    if (-not (Test-Path -LiteralPath '.rune-sdk/.git')) {
        git clone https://github.com/anomalyco/rune.git .rune-sdk
        if ($LASTEXITCODE -ne 0) { throw 'Rune clone failed' }
    }
    git -C .rune-sdk fetch origin $runeRevision
    if ($LASTEXITCODE -ne 0) { throw 'Rune fetch failed' }
    git -C .rune-sdk checkout --detach $runeRevision
    if ($LASTEXITCODE -ne 0) { throw 'Rune checkout failed' }
    cargo install --path .rune-sdk/crates/rune-cli --root .tools --locked
    if ($LASTEXITCODE -ne 0) { throw 'Rune CLI installation failed' }
    ./.tools/bin/rune.exe check --pins-only
    if ($LASTEXITCODE -ne 0) { throw 'Rune pins differ' }
} finally { Pop-Location }
