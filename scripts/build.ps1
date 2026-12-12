<#
.SYNOPSIS
Builds every plugin to WebAssembly, ready to install or publish.

.DESCRIPTION
Each plugin in plugins/ is built for wasm32-unknown-unknown and written to dist/<id>/ as plugin.json and plugin.wasm,
the folder Task Proxy's "Install from folder" takes.

-Sign signs both files with the Task Proxy update key, as CI does before publishing, from TAURI_SIGNING_PRIVATE_KEY
and TAURI_SIGNING_PRIVATE_KEY_PASSWORD. -Catalog then writes dist/catalog.json for the CDN. Each entry lists the plugin
spec versions it supports, and, from the catalog already published, the older versions that support a spec line the
new one dropped, so a Task Proxy that is not updated still finds the newest version it can run (spec/README.md).

Language packs in languages/<id>/pack.json are checked and copied to dist/languages/<id>/pack.json, signed with -Sign,
and listed in dist/languages/catalog.json with -Catalog (languages/README.md).

Theme packages in themes/<id>/package.json are checked as their format says, copied to dist/themes/<id>/package.json,
signed with -Sign, and listed in dist/themes/catalog.json with -Catalog, each entry with its categories and every theme's
seven colours, which Task Proxy shows before a package is installed (themes/README.md). As with language packs, the
catalog lists each package's newest version only.

The catalog of Ollama models for Task Proxy's Local Models tab, models/ollama/catalog.json, is checked as Task Proxy
reads it and copied to dist/models/ollama/catalog.json, signed with -Sign. Task Proxy uses it only when its signature
matches, else the copy built into it (services/resources/ollama/catalog.json in TaskProxyApp, kept the same).

-UpdateAppFixtures copies the test plugin into the TaskProxyApp checkout beside this repo, for its Rust tests, signed
with a new key made only for the tests, whose private half is deleted.

.PARAMETER PublishedCatalog
Where the catalog already published is read from, for the older versions -Catalog keeps. The CDN's unless given.
#>
[CmdletBinding()]
param(
    [switch]$Sign,
    [switch]$Catalog,
    [switch]$UpdateAppFixtures,
    [string]$PublishedCatalog
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$catalogRoot = 'https://cdn.myfi.ws/apps/task-proxy/plugins'
$languageRoot = 'https://cdn.myfi.ws/apps/task-proxy/languages'
$themeRoot = 'https://cdn.myfi.ws/apps/task-proxy/themes'
# Task Proxy's own theme categories, which a package may add themes to but never declare, and the seven colours of a theme.
$builtInThemeCategories = @('classic', 'colors', 'organic', 'electric', 'earth', 'sky', 'space', 'ocean')
$themeColors = @('background', 'title', 'primary', 'secondary', 'tertiary', 'active', 'button')
if (-not $PublishedCatalog) { $PublishedCatalog = "$catalogRoot/catalog.json" }

# Checks a language pack as Task Proxy does before it saves one, so a pack it would refuse is never published.
function Assert-LanguagePack($Pack, [string]$Folder) {
    if ($Pack.id -ne $Folder -or $Pack.id -notmatch '^[a-z0-9][a-z0-9-]*$') { throw "languages/$Folder/pack.json must have the id `"$Folder`"." }
    if ($Pack.version -notmatch '^\d+\.\d+\.\d+$') { throw "languages/$Folder/pack.json needs a version such as 2.1.0." }
    if (-not @($Pack.languages).Count) { throw "languages/$Folder/pack.json names no languages." }
    foreach ($language in $Pack.languages) {
        if (-not $language.id) { throw "languages/$Folder/pack.json has a language with no id." }
        foreach ($ext in @($language.extensions)) { if ($ext -notlike '.*') { throw "languages/$Folder/pack.json: $ext needs its dot." } }
    }
    if (-not $Pack.server.command -or $Pack.server.command -match '[|&;<>`$"''\r\n]') { throw "languages/$Folder/pack.json needs a server command that is a program, not a shell line." }
}

# Checks a theme package as its format says (themes/README.md), so a package Task Proxy would refuse is never published.
# Whether each theme reads well is checked by the taskproxy-theme-check crate, with Fabric UI.
function Assert-ThemePackage($Package, [string]$Folder) {
    $file = "themes/$Folder/package.json"
    # (As Task Proxy's is_slug: a lower case letter first, then lower case letters, digits and dashes, 64 at most)
    $slug = '^[a-z][a-z0-9-]{0,63}$'
    if ($Package.id -cne $Folder -or $Package.id -cnotmatch $slug) { throw "$file must have the id `"$Folder`", a lower case letter then lower case letters, digits and dashes, 64 at most." }
    if ($Package.version -notmatch '^\d+\.\d+\.\d+$') { throw "$file needs a version such as 1.0.0." }
    if (-not "$($Package.name)".Trim()) { throw "$file needs a name." }
    $declared = @()
    foreach ($category in @($Package.categories | Where-Object { $_ })) {
        if ("$($category.id)" -cnotmatch $slug) { throw "$file has the category id `"$($category.id)`", not a lower case letter then lower case letters, digits and dashes, 64 at most." }
        if ($category.id -in $builtInThemeCategories) { throw "$file declares the category `"$($category.id)`", which is Task Proxy's own: add themes to it without declaring it." }
        if ($category.id -cin $declared) { throw "$file declares the category `"$($category.id)`" twice." }
        if (-not "$($category.name)".Trim()) { throw "$file needs a name for the category `"$($category.id)`"." }
        $declared += $category.id
    }
    $themes = @($Package.themes | Where-Object { $_ })
    if (-not $themes.Count) { throw "$file has no themes." }
    $ids = @()
    $names = @()
    foreach ($theme in $themes) {
        if ("$($theme.id)" -cnotmatch $slug) { throw "$file has the theme id `"$($theme.id)`", not a lower case letter then lower case letters, digits and dashes, 64 at most." }
        if ($theme.id -cin $ids) { throw "$file has two themes with the id `"$($theme.id)`"." }
        $ids += $theme.id
        if (-not "$($theme.name)".Trim()) { throw "$file needs a name for the theme `"$($theme.id)`"." }
        if ($theme.name -in $names) { throw "$file has two themes named `"$($theme.name)`"." }
        $names += $theme.name
        if ($theme.category -cnotin $builtInThemeCategories -and $theme.category -cnotin $declared) {
            throw "$file puts the theme `"$($theme.id)`" in the category `"$($theme.category)`", which is neither Task Proxy's own nor one the package declares."
        }
        if ($theme.dark -isnot [bool]) { throw "$file needs `"dark`": true or false for the theme `"$($theme.id)`"." }
        foreach ($color in $themeColors) {
            $value = if ($theme.colors) { $theme.colors.$color }
            if ("$value" -notmatch '^#[0-9A-Fa-f]{6}$') { throw "$file needs the theme `"$($theme.id)`"'s $color colour as #rrggbb, not `"$value`"." }
        }
    }
}

# Checks the model catalog as Task Proxy reads it, so one it would leave models out of is never published.
function Assert-ModelCatalog($Catalog) {
    if (-not @($Catalog.models).Count) { throw 'models/ollama/catalog.json lists no models.' }
    foreach ($model in $Catalog.models) {
        if ($model.name -notmatch '^[A-Za-z0-9][A-Za-z0-9._\-/:]{0,199}$' -or $model.name -like '*..*') { throw "models/ollama/catalog.json: `"$($model.name)`" isn't a model name Ollama takes." }
        if (-not $model.title -or -not ($model.size -gt 0)) { throw "models/ollama/catalog.json: $($model.name) needs a title and its size in bytes." }
        foreach ($job in @($model.jobs)) { if ($job -notin @('commit', 'review', 'pages')) { throw "models/ollama/catalog.json: $($model.name) has the job `"$job`", not commit, review or pages." } }
    }
}

function Invoke-Native([string]$What, [scriptblock]$Command) {
    & $Command
    if ($LASTEXITCODE) { throw "$What failed with exit code $LASTEXITCODE." }
}

# A spec line is major.minor. An entry from before spec versions names only apiVersion 1, which is line 0.1.
function Get-SpecLines($Entry) {
    $specs = @($Entry.spec | Where-Object { $_ })
    if (-not $specs.Count -and $Entry.apiVersion -eq 1) { $specs = @('0.1.0') }
    @($specs | ForEach-Object { ($_ -split '\.')[0..1] -join '.' } | Sort-Object -Unique)
}

function ConvertTo-VersionKey([string]$Version) {
    [version]((($Version -split '\.') + @('0', '0', '0'))[0..2] -join '.')
}

# The older versions to keep listed beside a new one: for each spec line the new version does not support, the
# newest older version that does.
function Get-KeptVersions($New, $Published) {
    $published = @($Published | Where-Object { $_.id -eq $New.id } | ForEach-Object {
            $_
            @($_.versions | Where-Object { $_ })
        } | Where-Object { (ConvertTo-VersionKey $_.version) -lt (ConvertTo-VersionKey $New.version) })
    $covered = Get-SpecLines $New
    $kept = [ordered]@{}
    foreach ($old in $published | Sort-Object { ConvertTo-VersionKey $_.version } -Descending) {
        foreach ($line in Get-SpecLines $old) {
            if ($covered -contains $line -or $kept.Contains($line)) { continue }
            $kept[$line] = $old
        }
    }
    $seen = @{}
    @($kept.Values | Where-Object { -not $seen.ContainsKey($_.version) -and ($seen[$_.version] = $true) } | ForEach-Object {
            $entry = [ordered]@{}
            $_.PSObject.Properties | Where-Object { $_.Name -ne 'versions' } | ForEach-Object { $entry[$_.Name] = $_.Value }
            $entry
        })
}

function Invoke-Signer([string]$File, [string]$KeyFile, [string]$Password) {
    $arguments = @('@tauri-apps/cli@2', 'signer', 'sign')
    if ($KeyFile) { $arguments += @('-f', $KeyFile, '-p', $Password) }
    $arguments += $File
    Invoke-Native "Signing $File" { npx --yes @arguments | Out-Null }
}

# (Paths as they are: a folder named with [ ] is never read as a wildcard)
# (Back with Set-Location -LiteralPath: Pop-Location reads [ ] in a folder's name as a wildcard, 2026-12-10)
$startedIn = (Get-Location).ProviderPath
Set-Location -LiteralPath $root
try {
    Invoke-Native 'Building the plugins' { cargo build --release --target wasm32-unknown-unknown }
    $targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
    $built = Join-Path $targetDir 'wasm32-unknown-unknown/release'
    $dist = Join-Path $root 'dist'
    New-Item -ItemType Directory -Force -Path $dist | Out-Null
    $entries = @()
    $published = @()
    if ($Catalog) {
        try {
            # (Each entry on its own: Invoke-RestMethod gives a JSON list as one object, which matched a plugin's id
            # when any entry had it, so another plugin's older version could be kept as this one's)
            $published = @(Invoke-RestMethod $PublishedCatalog -TimeoutSec 60 | ForEach-Object { $_ })
        }
        catch {
            # Only a catalog never published has no older versions. Anything else (the CDN not answering) stops here:
            # the older versions are only in the published catalog, so a catalog written without them loses them for
            # good, and apps not updated would find no version they can run.
            $status = if ($_.Exception.PSObject.Properties['Response'] -and $_.Exception.Response) { [int]$_.Exception.Response.StatusCode } else { 0 }
            if ($status -ne 404) { throw "The published catalog could not be read from $PublishedCatalog, so the older versions it lists can't be kept. Nothing was written; run this again. $($_.Exception.Message)" }
            Write-Warning "No catalog is published at $PublishedCatalog yet, so there are no older versions to keep."
        }
    }
    foreach ($folder in Get-ChildItem -LiteralPath (Join-Path $root 'plugins') -Directory) {
        $manifest = Get-Content -LiteralPath (Join-Path $folder.FullName 'plugin.json') -Raw | ConvertFrom-Json
        if (-not @($manifest.spec | Where-Object { $_ -match '^\d+\.\d+\.\d+$' }).Count) {
            throw "$($folder.Name)/plugin.json must list the plugin spec versions it supports, as `"spec`": [`"0.1.0`"] (spec/README.md)."
        }
        $crate = (Select-String -LiteralPath (Join-Path $folder.FullName 'Cargo.toml') -Pattern '^name\s*=\s*"(.+)"').Matches[0].Groups[1].Value
        $out = Join-Path $dist $manifest.id
        New-Item -ItemType Directory -Force -Path $out | Out-Null
        Copy-Item -LiteralPath (Join-Path $folder.FullName 'plugin.json') -Destination (Join-Path $out 'plugin.json')
        Copy-Item -LiteralPath (Join-Path $built "$($crate -replace '-', '_').wasm") -Destination (Join-Path $out 'plugin.wasm')
        Write-Host "Built $($manifest.name) $($manifest.version) into $out" -ForegroundColor Green
        if ($Sign) {
            Invoke-Signer (Join-Path $out 'plugin.json')
            Invoke-Signer (Join-Path $out 'plugin.wasm')
        }
        if ($Catalog) {
            $base = "$catalogRoot/$($manifest.id)/$($manifest.version)"
            $entry = [ordered]@{
                id = $manifest.id; name = $manifest.name; version = $manifest.version
                spec = @($manifest.spec); apiVersion = $manifest.apiVersion
                description = $manifest.description; category = $manifest.category; icon = $manifest.icon
                permissions = $manifest.permissions
                manifest = "$base/plugin.json"; manifestSignature = (Get-Content -LiteralPath (Join-Path $out 'plugin.json.sig') -Raw).Trim()
                wasm = "$base/plugin.wasm"; wasmSignature = (Get-Content -LiteralPath (Join-Path $out 'plugin.wasm.sig') -Raw).Trim()
            }
            $kept = @(Get-KeptVersions ([pscustomobject]$entry) $published)
            if ($kept.Count) { $entry.versions = $kept }
            $entries += $entry
        }
    }
    if ($Catalog) {
        ConvertTo-Json -InputObject @($entries) -Depth 10 | Set-Content -LiteralPath (Join-Path $dist 'catalog.json')
        Write-Host "Wrote $(Join-Path $dist 'catalog.json')" -ForegroundColor Green
    }
    $languageDist = Join-Path $dist 'languages'
    $languageEntries = @()
    foreach ($folder in Get-ChildItem -LiteralPath (Join-Path $root 'languages') -Directory -ErrorAction SilentlyContinue) {
        $source = Join-Path $folder.FullName 'pack.json'
        $pack = Get-Content -LiteralPath $source -Raw | ConvertFrom-Json
        Assert-LanguagePack $pack $folder.Name
        $out = Join-Path $languageDist $pack.id
        New-Item -ItemType Directory -Force -Path $out | Out-Null
        Copy-Item -LiteralPath $source -Destination (Join-Path $out 'pack.json')
        Write-Host "Checked the $($pack.name) language pack $($pack.version)" -ForegroundColor Green
        if ($Sign) { Invoke-Signer (Join-Path $out 'pack.json') }
        if ($Catalog) {
            $languageEntries += [ordered]@{
                id = $pack.id; name = $pack.name; version = $pack.version; description = $pack.description
                extensions = @($pack.languages | ForEach-Object { @($_.extensions) + @($_.fileNames | Where-Object { $_ }) })
                pack = "$languageRoot/$($pack.id)/$($pack.version)/pack.json"
                packSignature = (Get-Content -LiteralPath (Join-Path $out 'pack.json.sig') -Raw).Trim()
            }
        }
    }
    if ($Catalog) {
        New-Item -ItemType Directory -Force -Path $languageDist | Out-Null
        ConvertTo-Json -InputObject @($languageEntries) -Depth 10 | Set-Content -LiteralPath (Join-Path $languageDist 'catalog.json')
        Write-Host "Wrote $(Join-Path $languageDist 'catalog.json')" -ForegroundColor Green
    }
    $themeDist = Join-Path $dist 'themes'
    $themeEntries = @()
    foreach ($folder in Get-ChildItem -LiteralPath (Join-Path $root 'themes') -Directory -ErrorAction SilentlyContinue) {
        $source = Join-Path $folder.FullName 'package.json'
        $package = Get-Content -LiteralPath $source -Raw | ConvertFrom-Json
        Assert-ThemePackage $package $folder.Name
        $out = Join-Path $themeDist $package.id
        New-Item -ItemType Directory -Force -Path $out | Out-Null
        Copy-Item -LiteralPath $source -Destination (Join-Path $out 'package.json')
        Write-Host "Checked the $($package.name) theme package $($package.version)" -ForegroundColor Green
        if ($Sign) { Invoke-Signer (Join-Path $out 'package.json') }
        if ($Catalog) {
            $themeEntries += [ordered]@{
                id = $package.id; name = $package.name; version = $package.version; description = $package.description
                credits = @($package.credits | Where-Object { $_ })
                categories = @($package.categories | Where-Object { $_ } | ForEach-Object { [ordered]@{ id = $_.id; name = $_.name } })
                themes = @($package.themes | ForEach-Object {
                        $theme = $_
                        $colors = [ordered]@{}
                        foreach ($color in $themeColors) { $colors[$color] = $theme.colors.$color }
                        [ordered]@{ id = $theme.id; name = $theme.name; category = $theme.category; dark = $theme.dark; colors = $colors }
                    })
                package = "$themeRoot/$($package.id)/$($package.version)/package.json"
                packageSignature = (Get-Content -LiteralPath (Join-Path $out 'package.json.sig') -Raw).Trim()
            }
        }
    }
    if ($Catalog) {
        New-Item -ItemType Directory -Force -Path $themeDist | Out-Null
        ConvertTo-Json -InputObject @($themeEntries) -Depth 10 | Set-Content -LiteralPath (Join-Path $themeDist 'catalog.json')
        Write-Host "Wrote $(Join-Path $themeDist 'catalog.json')" -ForegroundColor Green
    }
    $modelSource = Join-Path $root 'models/ollama/catalog.json'
    if (Test-Path -LiteralPath $modelSource) {
        Assert-ModelCatalog (Get-Content -LiteralPath $modelSource -Raw | ConvertFrom-Json)
        $modelOut = Join-Path $dist 'models/ollama'
        New-Item -ItemType Directory -Force -Path $modelOut | Out-Null
        Copy-Item -LiteralPath $modelSource -Destination (Join-Path $modelOut 'catalog.json')
        Write-Host "Checked the Ollama model catalog" -ForegroundColor Green
        if ($Sign) { Invoke-Signer (Join-Path $modelOut 'catalog.json') }
    }
    if ($UpdateAppFixtures) {
        $app = Join-Path (Split-Path $root -Parent) 'TaskProxyApp/services/tests/fixtures/plugins'
        if (-not (Test-Path -LiteralPath $app)) { throw "The TaskProxyApp checkout was not found at $app." }
        $fixture = Join-Path $app 'test'
        Copy-Item -LiteralPath (Join-Path $root 'test-plugin/plugin.json') -Destination (Join-Path $fixture 'plugin.json')
        Copy-Item -LiteralPath (Join-Path $built 'taskproxy_test_plugin.wasm') -Destination (Join-Path $fixture 'plugin.wasm')
        $work = Join-Path ([System.IO.Path]::GetTempPath()) ("tp-key-" + [guid]::NewGuid())
        New-Item -ItemType Directory -Path $work | Out-Null
        try {
            $key = Join-Path $work 'test.key'
            Invoke-Native 'Making a test key' { npx --yes '@tauri-apps/cli@2' signer generate -w $key -p '' --ci -f | Out-Null }
            Invoke-Signer (Join-Path $fixture 'plugin.json') $key ''
            Invoke-Signer (Join-Path $fixture 'plugin.wasm') $key ''
            Copy-Item -LiteralPath "$key.pub" -Destination (Join-Path $app 'test-signing.key.pub')
        }
        finally {
            Remove-Item -LiteralPath $work -Recurse -Force
        }
        Write-Host "Updated the test plugin in $fixture" -ForegroundColor Green
    }
}
finally {
    Set-Location -LiteralPath $startedIn
}
