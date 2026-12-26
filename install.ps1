& {
    $ErrorActionPreference = 'Stop'
    $PSNativeCommandUseErrorActionPreference = $false
    $scratch = $null
    $placed = $null
    $registering = $false
    $pathChanged = $false
    try {
        $os = Get-CimInstance Win32_OperatingSystem
        if ($os.ProductType -ne 1 -or [int]$os.BuildNumber -lt 26100) {
            throw 'Stampede requires Windows 11 24H2 or later.'
        }
        if ((Get-CimInstance Win32_Processor | Select-Object -First 1).Architecture -ne 9) {
            throw 'Stampede requires x64 Windows.'
        }

        $directory = Join-Path $env:LOCALAPPDATA 'stampede'
        $programRoot = Join-Path $directory 'program'
        $bin = Join-Path $directory 'bin'
        $task = 'stampede-' + [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
        if ((Get-ScheduledTask -TaskName $task -ErrorAction SilentlyContinue) -or
            (Test-Path -LiteralPath (Join-Path $bin 'stampede.cmd'))) {
            throw 'Stampede is already installed; use stampede update or stampede uninstall first.'
        }

        $root = $env:STAMPEDE_RELEASES_URL
        if (-not $root) { $root = 'https://github.com/d-flood/stampede/releases' }
        $uri = [uri]$root
        $proto = '=https'
        if ($uri.Scheme -eq 'http' -and $uri.Host -eq '127.0.0.1') { $proto = '=http,https' }
        elseif ($uri.Scheme -ne 'https') { throw 'Release downloads require HTTPS except on loopback.' }

        $download = 'latest/download'
        if ($env:STAMPEDE_RELEASE_VERSION) {
            $version = $env:STAMPEDE_RELEASE_VERSION.TrimStart('v')
            if ($version -notmatch '^\d+\.\d+\.\d+([+-][0-9A-Za-z.-]+)*$') { throw 'Invalid Release version.' }
            $download = "download/v$version"
        }
        $name = 'stampede-x86_64-windows.tar.gz'
        $url = "$($root.TrimEnd('/'))/$download/$name"
        $scratch = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
        New-Item -ItemType Directory -Path $scratch | Out-Null
        $archive = Join-Path $scratch $name
        foreach ($suffix in @('', '.sha256')) {
            & curl.exe -fsSL --proto $proto --proto-redir '=https' -o "$archive$suffix" "$url$suffix"
            if ($LASTEXITCODE -ne 0) { throw 'Cannot download the Stampede Release.' }
        }
        $expected = ((Get-Content -LiteralPath "$archive.sha256" -Raw).Trim() -split '\s+')[0]
        $sha256 = [Security.Cryptography.SHA256]::Create()
        $stream = [IO.File]::OpenRead($archive)
        try {
            $actual = [BitConverter]::ToString($sha256.ComputeHash($stream)).Replace('-', '')
        } finally {
            $stream.Dispose()
            $sha256.Dispose()
        }
        if ($expected -ne $actual) {
            throw 'The Stampede Release checksum does not match.'
        }

        $files = @('stampede.exe', 'conpty.dll', 'OpenConsole.exe', 'ConPTY-LICENSE.txt')
        if (-not $env:STAMPEDE_RELEASE_VERSION -or [version]($version -split '[-+]')[0] -ge [version]'0.18.0') {
            $files += 'Monty-LICENSE.txt'
        }
        $entries = @(& tar.exe -tzf $archive)
        if ($LASTEXITCODE -ne 0 -or (Compare-Object $files $entries -CaseSensitive)) {
            throw 'The Stampede Release has unexpected archive contents.'
        }
        $stage = Join-Path $scratch 'program'
        New-Item -ItemType Directory -Path $stage | Out-Null
        & tar.exe -xzf $archive -C $stage
        if ($LASTEXITCODE -ne 0) { throw 'Cannot extract Stampede.' }
        $info = & (Join-Path $stage 'stampede.exe') release-info
        if ($LASTEXITCODE -ne 0) { throw 'Cannot read the Stampede version.' }
        $version = ($info | ConvertFrom-Json).version
        if ($version -notmatch '^\d+\.\d+\.\d+([+-][0-9A-Za-z.-]+)*$') { throw 'Invalid Stampede version.' }
        if ($env:STAMPEDE_RELEASE_VERSION -and $version -ne $env:STAMPEDE_RELEASE_VERSION.TrimStart('v')) {
            throw 'The Stampede Release version does not match.'
        }
        $folder = Join-Path $programRoot $version
        if (Test-Path -LiteralPath $folder) { throw "$folder already exists." }
        New-Item -ItemType Directory -Path $programRoot -Force | Out-Null
        $placed = $folder
        New-Item -ItemType Directory -Path $folder | Out-Null
        foreach ($file in $files) {
            Copy-Item -LiteralPath (Join-Path $stage $file) -Destination $folder
        }
        $program = Join-Path $folder 'stampede.exe'

        $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
        if (($userPath -split ';') -notcontains $bin) {
            [Environment]::SetEnvironmentVariable('Path', ((@($userPath, $bin) -ne '') -join ';').TrimStart(';'), 'User')
            $pathChanged = $true
        }

        $registering = $true
        & $program install @args
        if ($LASTEXITCODE -ne 0) { throw 'Stampede installation failed.' }
        if (($env:Path -split ';') -notcontains $bin) { $env:Path += ";$bin" }
        $registering = $false
        $placed = $null
    } catch {
        if ($registering) {
            if (Get-ScheduledTask -TaskName $task -ErrorAction SilentlyContinue) {
                & schtasks.exe /End /TN $task | Out-Null
                & schtasks.exe /Delete /TN $task /F | Out-Null
            }
            foreach ($file in @('stampede.cmd', 'stampede.current')) {
                Remove-Item -LiteralPath (Join-Path $bin $file) -Force -ErrorAction SilentlyContinue
            }
        }
        if ($pathChanged) { [Environment]::SetEnvironmentVariable('Path', $userPath, 'User') }
        if ($placed) {
            for ($i = 0; $i -lt 60 -and (Test-Path -LiteralPath $placed); $i++) {
                Remove-Item -LiteralPath $placed -Recurse -Force -ErrorAction SilentlyContinue
                if (Test-Path -LiteralPath $placed) { Start-Sleep -Milliseconds 500 }
            }
        }
        throw "install.ps1: $($_.Exception.Message)"
    } finally {
        if ($scratch) { Remove-Item -LiteralPath $scratch -Recurse -Force -ErrorAction SilentlyContinue }
    }
} @args
