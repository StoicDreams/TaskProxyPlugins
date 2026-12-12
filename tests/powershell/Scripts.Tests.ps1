# scripts/build.ps1 and scripts/publish.ps1, run in a made-up project in a temporary folder, never in this repo, with
# stand-ins for cargo, npx (the signer) and git first on the PATH, and a stand-in for the CDN on this computer. Run with
# scripts/TestScripts.ps1.

BeforeAll {
    $root = Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
    $scripts = Join-Path $root 'scripts'
    $temps = [System.Collections.Generic.List[string]]::new()

    <# Output with PowerShell's error lines that wrap (`     | …` after the first) joined to the line before, so a message is
    matched whole however wide the terminal running the tests is (2026-12-11: one split across two lines in a narrow
    one), with its colour codes taken out first (2026-12-11: codes between the spaces before the `|`, and at the end of
    the line before it, kept a long message in pieces). #>
    function Join-Wrapped([string]$Text) { ($Text -replace '\x1b\[[0-9;]*m', '') -replace '[ \t]*\r?\n[ \t]*\|[ \t]*(?=\S)', ' ' }
    <# Runs a program to its end, with these values added to the environment, and gives its exit code and output. #>
    function Invoke-Program([string]$File, [string[]]$Arguments = @(), [string]$WorkingDirectory, [hashtable]$Environment = @{}) {
        $info = [System.Diagnostics.ProcessStartInfo]::new($File)
        foreach ($argument in $Arguments) { $info.ArgumentList.Add($argument) }
        $info.WorkingDirectory = $WorkingDirectory
        $info.UseShellExecute = $false
        $info.RedirectStandardOutput = $true
        $info.RedirectStandardError = $true
        foreach ($key in $Environment.Keys) { $info.Environment[$key] = [string]$Environment[$key] }
        try { $process = [System.Diagnostics.Process]::Start($info) }
        catch { throw "Could not run $File, which these tests need: $($_.Exception.Message)" }
        $output = $process.StandardOutput.ReadToEndAsync()
        $errors = $process.StandardError.ReadToEndAsync()
        if (-not $process.WaitForExit(180000)) {
            $process.Kill($true)
            throw "$File $($Arguments -join ' ') was still running after 3 minutes."
        }
        $process.WaitForExit()
        [pscustomobject]@{ Code = $process.ExitCode; Output = (Join-Wrapped ($output.Result + $errors.Result)) }
    }
    function New-TempFolder {
        $dir = [System.IO.Directory]::CreateTempSubdirectory('plugin-scripts-tests-').FullName
        # The real path, as the scripts see their folder (macOS's temporary folder is behind a link).
        if (-not $IsWindows) { $dir = (& realpath $dir) }
        $temps.Add($dir)
        $dir
    }
    function Write-File([string]$Dir, [string]$Path, [string]$Text) {
        $file = Join-Path $Dir $Path
        [void][System.IO.Directory]::CreateDirectory((Split-Path $file -Parent))
        [System.IO.File]::WriteAllText($file, $Text)
    }
    function Read-File([string]$Dir, [string]$Path) { [System.IO.File]::ReadAllText((Join-Path $Dir $Path)) }
    function Text([string]$Value) { [regex]::Escape($Value) }
    <# A stand-in program in $Bin (a shell script and a .cmd). #>
    function Write-Program([string]$Bin, [string]$Name, [string]$Sh, [string]$Cmd) {
        Write-File $Bin $Name $Sh
        if (-not $IsWindows) { [System.IO.File]::SetUnixFileMode((Join-Path $Bin $Name), [System.IO.UnixFileMode]'UserRead, UserWrite, UserExecute') }
        Write-File $Bin "$Name.cmd" $Cmd
    }
    function Get-Plugin([string]$Id, [string]$Version, [string[]]$Spec) {
        @{ id = $Id; name = "The $Id plugin"; version = $Version; spec = $Spec; apiVersion = 1; description = $Id; category = 'Tools'; icon = 'puzzle-piece'; permissions = @{ hosts = @() } } | ConvertTo-Json -Depth 5
    }
    <# A project with these plugins (id = @{ Version; Spec }), each "built" already, in a folder of this name. #>
    function New-Project([hashtable]$Plugins, [string]$Folder = 'Plugins') {
        $parent = New-TempFolder
        $dir = Join-Path $parent $Folder
        foreach ($name in 'build.ps1', 'publish.ps1') { Write-File $dir "scripts/$name" (Read-File $scripts $name) }
        $target = Join-Path $parent 'target'
        foreach ($id in $Plugins.Keys) {
            Write-File $dir "plugins/$id/plugin.json" (Get-Plugin $id $Plugins[$id].Version $Plugins[$id].Spec)
            Write-File $dir "plugins/$id/Cargo.toml" "[package]`nname = `"taskproxy-$id`"`nversion = `"$($Plugins[$id].Version)`"`n"
            Write-File $target "wasm32-unknown-unknown/release/taskproxy_$id.wasm" "wasm of $id"
        }
        $bin = Join-Path $parent 'bin'
        # cargo builds nothing: the plugins are there already
        Write-Program $bin 'cargo' "#!/bin/sh`nexit 0`n" "@exit /b 0`r`n"
        # The signer writes a signature beside the file named last
        Write-Program $bin 'npx' "#!/bin/sh`nfor a; do f=`$a; done`necho `"signature of `$(basename `"`$f`")`" > `"`$f.sig`"`n" "@echo off`r`n:next`r`nif `"%~2`"==`"`" goto done`r`nshift`r`ngoto next`r`n:done`r`necho signature of %~nx1> `"%~1.sig`"`r`n"
        [pscustomobject]@{ Dir = $dir; Bin = $bin; Environment = @{ PATH = "$bin$([System.IO.Path]::PathSeparator)$env:PATH"; CARGO_TARGET_DIR = $target } }
    }
    <# A stand-in for the CDN's catalog.json on its own thread: this text, or with none, this status. #>
    function Start-Cdn([string]$Catalog, [int]$Status = 200) {
        for ($try = 1; ; $try++) {
            # A free port, which another program could take before the listener does, so a taken one is tried again.
            $probe = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)
            $probe.Start()
            $port = $probe.LocalEndpoint.Port
            $probe.Stop()
            $listener = [System.Net.HttpListener]::new()
            $listener.Prefixes.Add("http://127.0.0.1:$port/")
            try { $listener.Start(); break }
            catch { $listener.Close(); if ($try -ge 10) { throw } }
        }
        $server = [powershell]::Create()
        [void]$server.AddScript({
                param($Listener, $Catalog, $Status)
                while ($Listener.IsListening) {
                    try { $context = $Listener.GetContext() } catch { break }
                    $context.Response.StatusCode = $Status
                    if ($Status -eq 200) {
                        $bytes = [System.Text.Encoding]::UTF8.GetBytes($Catalog)
                        $context.Response.ContentType = 'application/json'
                        $context.Response.OutputStream.Write($bytes, 0, $bytes.Length)
                    }
                    $context.Response.Close()
                }
            }).AddArgument($listener).AddArgument($Catalog).AddArgument($Status)
        $running = $server.BeginInvoke()
        [pscustomobject]@{ Url = "http://127.0.0.1:$port/catalog.json"; Listener = $listener; Server = $server; Running = $running }
    }
    function Stop-Cdn($Cdn) {
        $Cdn.Listener.Stop()
        $Cdn.Listener.Close()
        [void]$Cdn.Server.EndInvoke($Cdn.Running)
        $Cdn.Server.Dispose()
    }
    function Invoke-Build($Project, $Cdn) {
        Invoke-Program 'pwsh' @('-NoProfile', '-NonInteractive', '-File', (Join-Path $Project.Dir 'scripts' 'build.ps1'), '-Sign', '-Catalog', '-PublishedCatalog', $Cdn.Url) $Project.Dir $Project.Environment
    }
    <# A theme package as themes/README.md describes it: one declared category, a theme in it and one in Task Proxy's own
    ocean, which a test may change before writing it with Write-ThemePackage. #>
    function Get-ThemePackage([string]$Id = 'arcade') {
        @{
            id = $Id; name = 'Arcade'; version = '1.0.0'; description = 'Themes from the arcades.'
            credits = @(@{ name = 'A palette'; author = 'Someone'; license = 'MIT'; url = 'https://example.com/palette' })
            categories = @(@{ id = 'arcade'; name = 'Arcade' })
            themes = @(
                @{
                    id = 'vector'; name = 'Vector'; category = 'arcade'; dark = $true
                    colors = @{ background = '#05070d'; title = '#0b1a2a'; primary = '#39ff88'; secondary = '#1c2c3c'; tertiary = '#ff3df2'; active = '#39d0ff'; button = '#1f8f5a' }
                    look = @{ headingFont = 'tech'; texture = 'grid' }
                },
                @{
                    id = 'tide'; name = 'Tide'; category = 'ocean'; dark = $false
                    colors = @{ background = '#f4fbff'; title = '#d8eef8'; primary = '#0a4d6e'; secondary = '#cfe6f2'; tertiary = '#7a2e8c'; active = '#005f8f'; button = '#0b6e99' }
                }
            )
        }
    }
    function Write-ThemePackage($Project, $Package, [string]$Folder = $Package.id) {
        Write-File $Project.Dir "themes/$Folder/package.json" (ConvertTo-Json -InputObject $Package -Depth 10)
    }
    <# Builds a project with the alpha plugin and this theme package, with no plugin catalog published yet. #>
    function Invoke-ThemeBuild($Package, [string]$Folder = $Package.id) {
        $project = New-Project @{ alpha = @{ Version = '1.0.0'; Spec = @('0.1.0') } }
        Write-ThemePackage $project $Package $Folder
        $cdn = Start-Cdn '' 404
        try { $result = Invoke-Build $project $cdn } finally { Stop-Cdn $cdn }
        [pscustomobject]@{ Project = $project; Code = $result.Code; Output = $result.Output }
    }
    # What is published: alpha and beta, each supporting spec line 0.1 only
    $publishedCatalog = ConvertTo-Json -Depth 5 -InputObject @(
        @{ id = 'alpha'; name = 'The alpha plugin'; version = '1.0.0'; spec = @('0.1.0'); wasm = 'https://cdn.example/alpha/1.0.0/plugin.wasm' },
        @{ id = 'beta'; name = 'The beta plugin'; version = '1.5.0'; spec = @('0.1.0'); wasm = 'https://cdn.example/beta/1.5.0/plugin.wasm' }
    )
}

AfterAll {
    foreach ($dir in $temps) { Remove-Item -LiteralPath $dir -Recurse -Force -ErrorAction SilentlyContinue }
}

Describe 'build.ps1 -Catalog' {
    It "keeps a plugin's own older version for a spec line its new version dropped, never another plugin's" {
        # (Every published entry came back as one list, so alpha's older versions were looked for among beta's too, and
        # beta's 1.5.0 was kept as alpha's)
        $project = New-Project @{ alpha = @{ Version = '2.0.0'; Spec = @('0.2.0') }; beta = @{ Version = '3.0.0'; Spec = @('0.1.0', '0.2.0') } }
        $cdn = Start-Cdn $publishedCatalog
        try { $result = Invoke-Build $project $cdn } finally { Stop-Cdn $cdn }
        $result.Code | Should -Be 0 -Because $result.Output
        $catalog = Read-File $project.Dir 'dist/catalog.json' | ConvertFrom-Json
        $alpha = $catalog | Where-Object id -EQ 'alpha'
        $alpha.version | Should -Be '2.0.0'
        @($alpha.versions).Count | Should -Be 1
        "$($alpha.versions[0].id) $($alpha.versions[0].version)" | Should -Be 'alpha 1.0.0'
        $alpha.versions[0].wasm | Should -Be 'https://cdn.example/alpha/1.0.0/plugin.wasm'
        # beta still supports line 0.1, so it keeps none
        ($catalog | Where-Object id -EQ 'beta').PSObject.Properties.Name | Should -Not -Contain 'versions'
        $alpha.manifestSignature | Should -Be 'signature of plugin.json'
    }

    It "stops, writing no catalog, when the published catalog can't be read, rather than publish one without the older versions" {
        $project = New-Project @{ alpha = @{ Version = '2.0.0'; Spec = @('0.2.0') } }
        $cdn = Start-Cdn '' 503
        try { $result = Invoke-Build $project $cdn } finally { Stop-Cdn $cdn }
        $result.Code | Should -Not -Be 0
        $result.Output | Should -MatchExactly (Text 'The published catalog could not be read')
        Test-Path -LiteralPath (Join-Path $project.Dir 'dist' 'catalog.json') | Should -BeFalse
    }

    It 'with no catalog published yet, it writes the first, with no older versions' {
        $project = New-Project @{ alpha = @{ Version = '2.0.0'; Spec = @('0.2.0') } }
        $cdn = Start-Cdn '' 404
        try { $result = Invoke-Build $project $cdn } finally { Stop-Cdn $cdn }
        $result.Code | Should -Be 0 -Because $result.Output
        $catalog = @(Read-File $project.Dir 'dist/catalog.json' | ConvertFrom-Json)
        $catalog.Count | Should -Be 1
        $catalog[0].PSObject.Properties.Name | Should -Not -Contain 'versions'
    }

    It 'builds a project whose folder name has [ ] in it' {
        # (The folder was read as a wildcard, which no folder matched)
        $project = New-Project @{ alpha = @{ Version = '2.0.0'; Spec = @('0.1.0') } } 'Plugins [old]'
        $cdn = Start-Cdn $publishedCatalog
        try { $result = Invoke-Build $project $cdn } finally { Stop-Cdn $cdn }
        $result.Code | Should -Be 0 -Because $result.Output
        Read-File $project.Dir 'dist/alpha/plugin.wasm' | Should -Be 'wasm of alpha'
        (Read-File $project.Dir 'dist/catalog.json' | ConvertFrom-Json)[0].id | Should -Be 'alpha'
    }
}

Describe 'build.ps1 theme packages' {
    It "checks, copies, signs and catalogues a theme package, with its categories and every theme's colours" {
        $build = Invoke-ThemeBuild (Get-ThemePackage)
        $build.Code | Should -Be 0 -Because $build.Output
        (Read-File $build.Project.Dir 'dist/themes/arcade/package.json' | ConvertFrom-Json).id | Should -Be 'arcade'
        $catalog = @(Read-File $build.Project.Dir 'dist/themes/catalog.json' | ConvertFrom-Json)
        $catalog.Count | Should -Be 1
        $entry = $catalog[0]
        "$($entry.id) $($entry.name) $($entry.version)" | Should -Be 'arcade Arcade 1.0.0'
        $entry.package | Should -Be 'https://cdn.myfi.ws/apps/task-proxy/themes/arcade/1.0.0/package.json'
        $entry.packageSignature | Should -Be 'signature of package.json'
        $entry.credits[0].license | Should -Be 'MIT'
        "$($entry.categories[0].id) $($entry.categories[0].name)" | Should -Be 'arcade Arcade'
        @($entry.themes | ForEach-Object { "$($_.id) $($_.name) $($_.category) $($_.dark)" }) | Should -Be @('vector Vector arcade True', 'tide Tide ocean False')
        $vector = $entry.themes[0]
        @($vector.colors.PSObject.Properties.Name) | Should -Be @('background', 'title', 'primary', 'secondary', 'tertiary', 'active', 'button')
        "$($vector.colors.background) $($vector.colors.primary) $($vector.colors.button)" | Should -Be '#05070d #39ff88 #1f8f5a'
        # The catalog shows themes before they're installed; how they draw comes with the package
        $vector.PSObject.Properties.Name | Should -Not -Contain 'look'
    }

    It "refuses a package whose id isn't a slug Task Proxy takes" {
        $package = Get-ThemePackage '8-bit'
        $build = Invoke-ThemeBuild $package
        $build.Code | Should -Not -Be 0
        $build.Output | Should -MatchExactly (Text 'themes/8-bit/package.json must have the id "8-bit"')
        Test-Path -LiteralPath (Join-Path $build.Project.Dir 'dist/themes/catalog.json') | Should -BeFalse
    }

    It "refuses a package that declares one of Task Proxy's own categories" {
        $package = Get-ThemePackage
        $package.categories += @{ id = 'ocean'; name = 'Ocean' }
        $build = Invoke-ThemeBuild $package
        $build.Code | Should -Not -Be 0
        $build.Output | Should -MatchExactly (Text 'declares the category "ocean", which is Task Proxy''s own')
        Test-Path -LiteralPath (Join-Path $build.Project.Dir 'dist/themes/catalog.json') | Should -BeFalse
    }

    It 'refuses a theme in a category that is neither Task Proxy''s nor declared by the package' {
        $package = Get-ThemePackage
        $package.themes[0].category = 'pinball'
        $build = Invoke-ThemeBuild $package
        $build.Code | Should -Not -Be 0
        $build.Output | Should -MatchExactly (Text 'puts the theme "vector" in the category "pinball"')
        Test-Path -LiteralPath (Join-Path $build.Project.Dir 'dist/themes/catalog.json') | Should -BeFalse
    }

    It 'refuses a theme colour that is not #rrggbb' {
        $package = Get-ThemePackage
        $package.themes[1].colors.active = '#05f'
        $build = Invoke-ThemeBuild $package
        $build.Code | Should -Not -Be 0
        $build.Output | Should -MatchExactly (Text 'needs the theme "tide"''s active colour as #rrggbb, not "#05f"')
        Test-Path -LiteralPath (Join-Path $build.Project.Dir 'dist/themes/catalog.json') | Should -BeFalse
    }
}

Describe 'publish.ps1' {
    It "stops when git can't say what changed, rather than take every plugin for unchanged" {
        $project = New-Project @{ alpha = @{ Version = '2.0.0'; Spec = @('0.1.0') } }
        # A git with a commit to compare with, whose status fails
        Write-Program $project.Bin 'git' "#!/bin/sh`nif [ `"`$1`" = status ]; then echo 'fatal: index file corrupt' >&2; exit 128; fi`nexit 0`n" "@if `"%1`"==`"status`" (echo fatal: index file corrupt 1>&2 & exit /b 128)`r`n@exit /b 0`r`n"
        $result = Invoke-Program 'pwsh' @('-NoProfile', '-NonInteractive', '-File', (Join-Path $project.Dir 'scripts' 'publish.ps1')) $project.Dir $project.Environment
        $result.Code | Should -Not -Be 0
        $result.Output | Should -MatchExactly (Text 'git status failed with exit code 128')
        $result.Output | Should -Not -MatchExactly (Text 'unchanged')
        $result.Output | Should -Not -MatchExactly (Text 'Ready to commit.')
    }

    It 'gives a changed theme package a new version and checks that its themes read well' {
        $project = New-Project @{ alpha = @{ Version = '1.0.0'; Spec = @('0.1.0') } }
        $package = Get-ThemePackage
        $package.description = 'Changed since the last commit.'
        Write-ThemePackage $project $package
        # A git whose last commit has the package at 1.0.0, in which only themes/ changed
        Write-Program $project.Bin 'git' "#!/bin/sh`ncase `"`$1`" in`n  status) case `"`$*`" in *themes/arcade*) echo ' M themes/arcade/package.json';; esac;;`n  show) echo '{ `"version`": `"1.0.0`" }';;`nesac`nexit 0`n" "@echo off`r`nif `"%1`"==`"status`" (echo %* | findstr themes/arcade >nul && echo  M themes/arcade/package.json)`r`nif `"%1`"==`"show`" echo { `"version`": `"1.0.0`" }`r`nexit /b 0`r`n"
        # A cargo that says what it was asked to do
        $log = Join-Path $project.Bin 'cargo.log'
        Write-Program $project.Bin 'cargo' "#!/bin/sh`necho `"`$*`" >> '$log'`nexit 0`n" "@echo %*>> `"$log`"`r`n@exit /b 0`r`n"
        $result = Invoke-Program 'pwsh' @('-NoProfile', '-NonInteractive', '-File', (Join-Path $project.Dir 'scripts' 'publish.ps1')) $project.Dir $project.Environment
        $result.Code | Should -Be 0 -Because $result.Output
        (Read-File $project.Dir 'themes/arcade/package.json' | ConvertFrom-Json).version | Should -Be '1.0.1'
        (Read-File $project.Dir 'plugins/alpha/plugin.json' | ConvertFrom-Json).version | Should -Be '1.0.0'
        (Read-File $project.Dir 'dist/themes/arcade/package.json' | ConvertFrom-Json).version | Should -Be '1.0.1'
        @((Read-File $project.Bin 'cargo.log') -split '\r?\n' | ForEach-Object { $_.Trim() }) | Should -Contain 'test -p taskproxy-theme-check'
        # Running it again before committing doesn't increment it twice
        $again = Invoke-Program 'pwsh' @('-NoProfile', '-NonInteractive', '-File', (Join-Path $project.Dir 'scripts' 'publish.ps1')) $project.Dir $project.Environment
        $again.Code | Should -Be 0 -Because $again.Output
        (Read-File $project.Dir 'themes/arcade/package.json' | ConvertFrom-Json).version | Should -Be '1.0.1'
    }
}

Describe 'deploy.yml' {
    It 'gives every job read access to the repository and nothing more' {
        # (Without this, the jobs ran with whatever the repository's default token allows, which can be writing to it;
        # the plugins go to the CDN, never to GitHub)
        $workflow = (Read-File $root '.github/workflows/deploy.yml') -replace "`r`n", "`n"
        $top = [regex]::Match($workflow, '(?m)^permissions:\n((?: +.+\n)+)')
        $top.Success | Should -BeTrue -Because 'the workflow sets its permissions before its jobs'
        $top.Index | Should -BeLessThan $workflow.IndexOf("`njobs:")
        @($top.Groups[1].Value.Trim() -split "\n" | ForEach-Object { $_.Trim() }) | Should -Be @('contents: read')
        @([regex]::Matches($workflow, '(?m)^ +[a-z-]+: write\b')).Count | Should -Be 0
    }
}
