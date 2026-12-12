<#
.SYNOPSIS
Prepares the plugins for a commit: formats the code, gives each changed plugin a new version, then runs the checks CI
runs and builds every plugin.

.DESCRIPTION
Run this before every commit, or select it in Task Proxy's Git Controller to run it before each commit. If any step
fails, it stops and fails, so the commit is cancelled. A push to main publishes every plugin, language pack and theme package, so one that
changed needs a new version, or installed copies would never update.

Steps:
1. Format the Rust code with cargo fmt.
2. Increment the version of each plugin, language pack and theme package that changed since the last commit (a
   plugin's in its Cargo.toml and plugin.json, a pack's in its pack.json, a theme package's in its package.json), unless
   it already has a new version. A change to the SDK changes every plugin. Running this again before committing does
   not increment it twice.
3. Check that every plugin's Cargo.toml and plugin.json versions match.
4. Lint with clippy, failing on any warning, as CI does.
5. Run the scripts' own tests (tests/powershell, with Pester), then every Rust test, then taskproxy-theme-check, which
   refuses a theme that doesn't read well with Fabric UI.
6. Build every plugin to WebAssembly, into dist/<id>, check every language pack, into dist/languages/<id>, and check
   every theme package, into dist/themes/<id>.
7. Write the Jira and GitHub demo screens to plugins/jira/demo and plugins/github/demo, which TaskProxyApp's website
   recordings read from this checkout.

Nothing here writes into TaskProxyApp, so publishing plugins never needs an app commit or release. Its tests keep the
test plugin they were written for; when the test plugin itself changes, this says so, and build.ps1
-UpdateAppFixtures copies it there for a test that needs it.

.PARAMETER Version
Which part of a changed plugin's version to increment.

.PARAMETER SkipVersionBump
Leave versions as they are.
#>
[CmdletBinding()]
param(
    [ValidateSet('patch', 'minor', 'major')]
    [string]$Version = 'patch',
    [switch]$SkipVersionBump
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }

function Invoke-Check([string]$Name, [scriptblock]$Command) {
    Write-Host "== $Name" -ForegroundColor Cyan
    $global:LASTEXITCODE = 0
    & $Command
    if ($LASTEXITCODE) { throw "$Name failed with exit code $LASTEXITCODE." }
}

# Runs git where failing is an answer, such as a file not in the last commit, rather than an error. PowerShell 7 stops
# on a native command's failure when $PSNativeCommandUseErrorActionPreference is on, so it is off in here.
function Invoke-GitQuietly {
    $PSNativeCommandUseErrorActionPreference = $false
    $output = git @args 2>$null
    $ok = $LASTEXITCODE -eq 0
    $global:LASTEXITCODE = 0
    [pscustomobject]@{ Ok = $ok; Output = $output }
}

function Test-Committed {
    return (Invoke-GitQuietly rev-parse --verify --quiet HEAD).Ok
}

# The version in a manifest as the last commit has it, or null when the commit doesn't have the file.
function Get-CommittedVersion([string]$Path) {
    $old = Invoke-GitQuietly show "HEAD:$Path"
    if (-not $old.Ok) { return $null }
    return Get-ManifestVersion ($old.Output -join "`n")
}

# Whether anything under these paths differs from the last commit, including new files.
function Test-Changed([string[]]$Paths) {
    if (-not (Test-Committed)) { return $true }
    $global:LASTEXITCODE = 0
    $status = git status --porcelain --untracked-files=all -- @Paths
    # (A git that can't say counts as no answer, never as nothing changed: a changed plugin left at its version is
    # never updated where it's installed)
    if ($LASTEXITCODE) { throw "git status failed with exit code $LASTEXITCODE, so what changed isn't known." }
    return [bool]$status
}

function Get-CargoVersion([string]$Text) {
    $match = [regex]::Match($Text, '(?m)^version\s*=\s*"([^"]+)"')
    if (-not $match.Success) { throw 'No version found in Cargo.toml.' }
    return $match.Groups[1].Value
}

function Get-ManifestVersion([string]$Text) {
    $match = [regex]::Match($Text, '"version"\s*:\s*"([^"]+)"')
    if (-not $match.Success) { throw 'No version found in plugin.json.' }
    return $match.Groups[1].Value
}

function Step-Version([string]$Current, [string]$Part) {
    $parts = $Current.Split('.') | ForEach-Object { [int]$_ }
    switch ($Part) {
        'major' { return "$($parts[0] + 1).0.0" }
        'minor' { return "$($parts[0]).$($parts[1] + 1).0" }
        default { return "$($parts[0]).$($parts[1]).$($parts[2] + 1)" }
    }
}

# Writes text back without changing the file's line endings or adding a final newline it did not have.
function Set-Text([string]$Path, [string]$Text) {
    [System.IO.File]::WriteAllText($Path, $Text)
}

function Update-PluginVersions {
    Write-Host "== Increment the $Version version of changed plugins" -ForegroundColor Cyan
    $committed = Test-Committed
    $sdkChanged = Test-Changed @('sdk')
    foreach ($folder in Get-ChildItem -LiteralPath (Join-Path $root 'plugins') -Directory) {
        $relative = "plugins/$($folder.Name)"
        # Its demo screens only follow its code, so they alone are no reason for a new version.
        if (-not $sdkChanged -and -not (Test-Changed @($relative, ":(exclude)$relative/demo"))) {
            Write-Host "  $($folder.Name): unchanged"
            continue
        }
        $cargoPath = Join-Path $folder.FullName 'Cargo.toml'
        $manifestPath = Join-Path $folder.FullName 'plugin.json'
        $cargo = Get-Content -LiteralPath $cargoPath -Raw
        $manifest = Get-Content -LiteralPath $manifestPath -Raw
        $current = Get-ManifestVersion $manifest
        $previous = $null
        if ($committed) { $previous = Get-CommittedVersion "$relative/plugin.json" }
        if (-not $previous) {
            Write-Host "  $($folder.Name): new, keeping $current"
            continue
        }
        if ($current -ne $previous) {
            Write-Host "  $($folder.Name): already $current (was $previous)"
            continue
        }
        $next = Step-Version $current $Version
        $cargoVersion = Get-CargoVersion $cargo
        Set-Text $manifestPath ([regex]::new('"version"(\s*):(\s*)"[^"]+"').Replace($manifest, "`"version`"`$1:`$2`"$next`"", 1))
        Set-Text $cargoPath ([regex]::new('(?m)^version(\s*)=(\s*)"' + [regex]::Escape($cargoVersion) + '"').Replace($cargo, "version`$1=`$2`"$next`"", 1))
        Write-Host "  $($folder.Name): $current -> $next" -ForegroundColor Green
    }
}

# A changed language pack needs a new version too, or installed copies would never update.
function Update-LanguageVersions {
    Write-Host "== Increment the $Version version of changed language packs" -ForegroundColor Cyan
    $committed = Test-Committed
    foreach ($folder in Get-ChildItem -LiteralPath (Join-Path $root 'languages') -Directory -ErrorAction SilentlyContinue) {
        $relative = "languages/$($folder.Name)"
        if (-not (Test-Changed @($relative))) {
            Write-Host "  $($folder.Name): unchanged"
            continue
        }
        $path = Join-Path $folder.FullName 'pack.json'
        $text = Get-Content -LiteralPath $path -Raw
        $current = Get-ManifestVersion $text
        $previous = $null
        if ($committed) { $previous = Get-CommittedVersion "$relative/pack.json" }
        if (-not $previous -or $current -ne $previous) {
            Write-Host "  $($folder.Name): keeping $current"
            continue
        }
        $next = Step-Version $current $Version
        Set-Text $path ([regex]::new('"version"(\s*):(\s*)"[^"]+"').Replace($text, "`"version`"`$1:`$2`"$next`"", 1))
        Write-Host "  $($folder.Name): $current -> $next" -ForegroundColor Green
    }
}

# A changed theme package needs a new version too, or installed copies would never update.
function Update-ThemeVersions {
    Write-Host "== Increment the $Version version of changed theme packages" -ForegroundColor Cyan
    $committed = Test-Committed
    foreach ($folder in Get-ChildItem -LiteralPath (Join-Path $root 'themes') -Directory -ErrorAction SilentlyContinue) {
        $relative = "themes/$($folder.Name)"
        if (-not (Test-Changed @($relative))) {
            Write-Host "  $($folder.Name): unchanged"
            continue
        }
        $path = Join-Path $folder.FullName 'package.json'
        $text = Get-Content -LiteralPath $path -Raw
        $current = Get-ManifestVersion $text
        $previous = $null
        if ($committed) { $previous = Get-CommittedVersion "$relative/package.json" }
        if (-not $previous -or $current -ne $previous) {
            Write-Host "  $($folder.Name): keeping $current"
            continue
        }
        $next = Step-Version $current $Version
        Set-Text $path ([regex]::new('"version"(\s*):(\s*)"[^"]+"').Replace($text, "`"version`"`$1:`$2`"$next`"", 1))
        Write-Host "  $($folder.Name): $current -> $next" -ForegroundColor Green
    }
}

function Assert-VersionsMatch {
    Write-Host '== Check that each plugin has one version' -ForegroundColor Cyan
    foreach ($folder in Get-ChildItem -LiteralPath (Join-Path $root 'plugins') -Directory) {
        $cargo = Get-CargoVersion (Get-Content -LiteralPath (Join-Path $folder.FullName 'Cargo.toml') -Raw)
        $manifest = Get-ManifestVersion (Get-Content -LiteralPath (Join-Path $folder.FullName 'plugin.json') -Raw)
        if ($cargo -ne $manifest) {
            throw "$($folder.Name) is version $cargo in Cargo.toml but $manifest in plugin.json."
        }
    }
}

# (Paths as they are: a folder named with [ ] is never read as a wildcard)
# (Back with Set-Location -LiteralPath: Pop-Location reads [ ] in a folder's name as a wildcard, 2026-12-10)
$startedIn = (Get-Location).ProviderPath
Set-Location -LiteralPath $root
try {
    Invoke-Check 'Format the Rust code' { cargo fmt --all }
    if (-not $SkipVersionBump) {
        Update-PluginVersions
        Update-LanguageVersions
        Update-ThemeVersions
    }
    Assert-VersionsMatch
    # The scripts' own tests (tests/powershell, with Pester), on this computer only: CI tests the plugins.
    if (Test-Path -LiteralPath (Join-Path $root 'tests/powershell')) {
        Invoke-Check "Run the scripts' tests" { & (Join-Path $PSScriptRoot 'TestScripts.ps1') }
    }
    Invoke-Check 'Lint' { cargo clippy --workspace --all-targets -- -D warnings }
    Invoke-Check 'Run the tests' { cargo test --workspace }
    Invoke-Check 'Check that every theme reads well' { cargo test -p taskproxy-theme-check }
    Invoke-Check 'Build the plugins' { & (Join-Path $PSScriptRoot 'build.ps1') }
    Invoke-Check 'Write the Jira demo screens' {
        cargo run --quiet -p taskproxy-jira --example demo -- (Join-Path $root 'plugins/jira/demo') | Out-Null
    }
    Invoke-Check 'Write the GitHub demo screens' {
        cargo run --quiet -p taskproxy-github --example demo -- (Join-Path $root 'plugins/github/demo') | Out-Null
    }
    if (Test-Changed @('test-plugin')) {
        Write-Host 'The test plugin changed. If a TaskProxyApp test needs the change, run ./scripts/build.ps1 -UpdateAppFixtures and commit it there.' -ForegroundColor Yellow
    }
    Write-Host 'Ready to commit.' -ForegroundColor Green
}
finally {
    Set-Location -LiteralPath $startedIn
}
