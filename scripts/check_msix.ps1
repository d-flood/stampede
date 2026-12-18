$ErrorActionPreference = 'Stop'
$stage = (Resolve-Path app/target/msix).Path
$manifest = [xml](Get-Content -Raw "$stage\AppxManifest.xml")
$identity = $manifest.Package.Identity
if (Get-AppxPackage -Name $identity.Name) { throw 'Run this check on a clean runner.' }
$sdk = (Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\10.*\x64\signtool.exe" |
    Sort-Object { [version]$_.Directory.Parent.Name } | Select-Object -Last 1).DirectoryName
$package = "$env:RUNNER_TEMP\stampede-work.msix"
Copy-Item store/stampede-work-x86_64-windows.msix $package
$certificate = New-SelfSignedCertificate -Type Custom -Subject $identity.Publisher -KeyUsage DigitalSignature -CertStoreLocation Cert:\CurrentUser\My -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}')
$public = "$env:RUNNER_TEMP\store.cer"
Export-Certificate -Cert $certificate -FilePath $public | Out-Null
$trusted = Import-Certificate -FilePath $public -CertStoreLocation Cert:\LocalMachine\TrustedPeople

function Install-StampedePackage {
    & "$sdk\signtool.exe" sign /fd SHA256 /sha1 $certificate.Thumbprint $package | Out-Host
    if ($LASTEXITCODE -ne 0) { throw 'Cannot sign the test package.' }
    Add-AppxPackage -Path $package -ForceApplicationShutdown
    $installed = Get-AppxPackage -Name $identity.Name
    if ($installed.Version -ne [version]$identity.Version) { throw 'Unexpected package version.' }
    return $installed
}

function Test-StampedeLaunch($installed) {
    $config = "$env:LOCALAPPDATA\Packages\$($installed.PackageFamilyName)\LocalState\config"
    Start-Process "shell:AppsFolder\$($installed.PackageFamilyName)!App"
    for ($i = 0; $i -lt 90; $i++) {
        Start-Sleep -Milliseconds 500
        if (!(Test-Path "$config\port")) { continue }
        $port = Get-Content "$config\port"
        try { $version = Invoke-RestMethod -Uri "http://127.0.0.1:$port/api/version" -TimeoutSec 2 } catch { continue }
        if (!$version.version -or !$version.released) { throw 'Expected a Release Host.' }
        $processes = Get-CimInstance Win32_Process -Filter "Name='stampede.exe'" |
            Where-Object { $_.ExecutablePath -eq "$($installed.InstallLocation)\stampede.exe" }
        $server = $processes | Where-Object { $_.CommandLine -match ' serve --login-task' }
        $tray = $processes | Where-Object { $_.CommandLine -match ' tray --open' }
        if ($server -and $tray -and (Get-NetTCPConnection -State Listen -LocalPort $port).OwningProcess -eq $server.ProcessId) {
            if (Get-ScheduledTask -TaskName 'stampede-*' -ErrorAction SilentlyContinue) { throw 'Store install created a scheduled task.' }
            if (Get-ItemPropertyValue 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' Stampede -ErrorAction SilentlyContinue) { throw 'Store install created a Run key.' }
            return $port
        }
    }
    Get-Content "$config\host.log" -ErrorAction SilentlyContinue | Write-Host
    throw 'Failed to launch the packaged Host and tray.'
}

try {
    if (!(Get-AppxPackage -Name Microsoft.VCLibs.140.00.UWPDesktop | Where-Object { $_.Architecture -eq 'X64' -and $_.Version -ge [version]'14.0.30704.0' })) {
        $libraries = "$env:RUNNER_TEMP\vclibs.appx"
        Invoke-WebRequest -UseBasicParsing -Uri 'https://aka.ms/Microsoft.VCLibs.x64.14.00.Desktop.appx' -OutFile $libraries
        Add-AppxPackage -Path $libraries
    }
    $installed = Install-StampedePackage
    $port = Test-StampedeLaunch $installed
    $identity.Version = $identity.Version -replace '\.0$', '.1'
    $manifest.Save("$stage\AppxManifest.xml")
    & "$sdk\makeappx.exe" pack /o /l /d $stage /p $package
    if ($LASTEXITCODE -ne 0) { throw 'Cannot pack the test update.' }
    $updated = Install-StampedePackage
    if ((Test-StampedeLaunch $updated) -ne $port) { throw 'The PWA origin changed during update.' }
} finally {
    Get-AppxPackage -Name $identity.Name | Remove-AppxPackage
    Remove-Item $trusted.PSPath
    Remove-Item $certificate.PSPath
}
if (Get-AppxPackage -Name $identity.Name) { throw 'The package was not removed.' }
if (Get-Process stampede -ErrorAction SilentlyContinue) { throw 'Stampede is still running after removal.' }
