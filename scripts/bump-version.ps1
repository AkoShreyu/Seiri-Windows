Param(
    [Parameter(Mandatory = $true, Position = 0)]
    [string]$NewVersion
)

$ErrorActionPreference = "Stop"

if ($NewVersion -notmatch '^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$') {
    Write-Error "Invalid SemVer string: '$NewVersion'"
    exit 1
}

$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..")
$CargoToml = Join-Path $RepoRoot "Cargo.toml"
$Content = Get-Content -Path $CargoToml -Raw -Encoding UTF8

$Pattern = '(?ms)(\[workspace\.package\].*?^version\s*=\s*")([^"]+)(")'
$Match = [regex]::Match($Content, $Pattern)
if (-not $Match.Success) {
    Write-Error "Could not find [workspace.package] version in Cargo.toml"
    exit 1
}

$OldVersion = $Match.Groups[2].Value
$Updated = $Content.Substring(0, $Match.Groups[2].Index) + $NewVersion + $Content.Substring($Match.Groups[2].Index + $Match.Groups[2].Length)
[System.IO.File]::WriteAllText($CargoToml, $Updated, [System.Text.UTF8Encoding]::new($false))

Write-Host "Updated workspace version: $OldVersion -> $NewVersion"
Write-Host "Next steps:"
Write-Host "  1. Update CHANGELOG.md and STATUS.md with $NewVersion"
Write-Host "  2. Run: cargo check --workspace; cargo test --workspace"
Write-Host "  3. Commit: git commit -am `"chore(release): bump version to $NewVersion`""
Write-Host "  4. Tag (when releasing): git tag -a v$NewVersion -m `"Release v$NewVersion`""
