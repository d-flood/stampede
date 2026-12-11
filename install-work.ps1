& {
    $ErrorActionPreference = 'Stop'
    $PSNativeCommandUseErrorActionPreference = $false
    $scratch = $null
    try {
        $os = Get-CimInstance Win32_OperatingSystem
        if ($os.ProductType -ne 1 -or [int]$os.BuildNumber -lt 26100) { throw 'Stampede Work requires Windows 11 24H2 or later.' }
        if ((Get-CimInstance Win32_Processor | Select-Object -First 1).Architecture -ne 9) { throw 'Stampede Work requires x64 Windows.' }
        if (Get-Process -Name stampede-work -ErrorAction SilentlyContinue) { throw 'Quit Stampede Work before installing an update.' }

        $root = $env:STAMPEDE_RELEASES_URL
        if (-not $root) { $root = 'https://github.com/d-flood/stampede/releases' }
        $uri = [uri]$root
        $proto = '=https'
        if ($uri.Scheme -eq 'http' -and $uri.Host -eq '127.0.0.1') { $proto = '=http,https' }
        elseif ($uri.Scheme -ne 'https') { throw 'Release downloads require HTTPS except on loopback.' }
        $name = 'stampede-work-x86_64-windows.exe'
        $release = "$($root.TrimEnd('/'))/download/v@VERSION@"
        $url = "$release/$name"
        $scratch = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
        New-Item -ItemType Directory -Path $scratch | Out-Null
        $installer = Join-Path $scratch $name
        foreach ($suffix in @('', '.minisig')) {
            & curl.exe -fsSL --proto $proto --proto-redir '=https' -o "$installer$suffix" "$url$suffix"
            if ($LASTEXITCODE -ne 0) { throw 'Cannot download the Stampede Work Release.' }
        }
        $verifier = Join-Path $scratch 'verify-release.exe'
        & curl.exe -fsSL --proto $proto --proto-redir '=https' -o $verifier "$release/stampede-verify-x86_64-windows.exe"
        if ($LASTEXITCODE -ne 0) { throw 'Cannot download the Release verifier.' }
        if ((Get-FileHash -Algorithm SHA256 -LiteralPath $verifier).Hash -ne '@VERIFY_X86_64@') { throw 'Release verifier checksum does not match.' }
        & $verifier $installer "$installer.minisig" '@SIGNING@' '@RECOVERY@'
        if ($LASTEXITCODE -ne 0) { throw 'Stampede Work is not signed by a trusted Release key.' }
        $process = Start-Process -FilePath $installer -ArgumentList '/S' -Wait -PassThru
        if ($process.ExitCode -ne 0) { throw "Stampede Work installation failed (exit $($process.ExitCode))." }
        Write-Host 'Installed Stampede Work. Open it from the Start menu.'
    } catch {
        throw "install-work.ps1: $($_.Exception.Message)"
    } finally {
        if ($scratch) { Remove-Item -LiteralPath $scratch -Recurse -Force -ErrorAction SilentlyContinue }
    }
}
