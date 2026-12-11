$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath $PSScriptRoot
if (Test-Path -LiteralPath 'D:\cargo\registry') { $env:CARGO_HOME = 'D:\cargo' }
$env:CARGO_TARGET_DIR = Join-Path $PSScriptRoot 'target'
cargo run --locked
