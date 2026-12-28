$ErrorActionPreference = 'Stop'
$stage = $env:OBF_UPDATE_STAGE
$target = $env:OBF_UPDATE_TARGET
$backup = Join-Path $stage 'previous'
$archive = $env:JBOTS_UPDATE_ARCHIVE
$jbots = [bool]$env:JBOTS_UPDATE_SHA256 -or [bool]$archive
$root = if ($jbots) { 'JBots' } else { 'OpenBitFun' }
$exe = if ($jbots) { 'jbots-desktop.exe' } else { 'openbitfun-desktop.exe' }
$staged = Join-Path $stage $root
$keepBackup = $false
$receipt = $env:OBF_UPDATE_RECEIPT
$installer = $env:OBF_UPDATE_INSTALLER
$restartArguments = $env:OBF_UPDATE_ARGUMENTS
$result = @{version = $env:OBF_UPDATE_VERSION; success = $false; error = $null; rebootRequired = $false}
if ($jbots) { $result.errorCode = 'installFailed' }
$parent = Get-Process -Id ([int]$env:OBF_UPDATE_PARENT)
# Acquire the process handle before asking the application to exit.
$null = $parent.Handle
[System.IO.FileStream]$installerHandle = $null
if ($jbots) {
    if ([bool]$installer -eq [bool]$archive -or $env:JBOTS_UPDATE_SHA256 -notmatch '\A[0-9a-f]{64}\z') {
        throw 'Invalid JBots handoff.'
    }
    if ($archive) { Add-Type -AssemblyName System.IO.Compression }
    $restartArguments = $null
    $package = if ($installer) { $installer } else { $archive }
    $installerHandle = [System.IO.File]::Open($package, 'Open', 'Read', 'Read')
} elseif ($installer) {
    $installerHandle = [System.IO.File]::Open($installer, 'Open', 'Read', 'Read')
}
$lock = $null

function Assert-JBotsIdentity($directory, $version) {
    $manifest = Join-Path $directory 'openbitfun-package.json'
    foreach ($path in @($manifest, (Join-Path $directory $exe))) {
        if (-not [IO.File]::Exists($path) -or
            ([IO.File]::GetAttributes($path) -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Invalid JBots installation files.'
        }
    }
    $info = Get-Content -LiteralPath $manifest -Raw | ConvertFrom-Json
    if ($info.bundleId -cne 'com.jbots.desktop' -or $info.executable -cne $exe -or
        $info.productId -cne 'jbots' -or $info.dataNamespace -cne 'jbots' -or
        ($null -ne $info.target -and $info.target -cne 'x86_64-pc-windows-msvc') -or
        $info.version -cne $version) {
        throw 'Unexpected JBots package identity or version.'
    }
}

function Get-JBotsInstallScope($version) {
    for ($dir = [IO.DirectoryInfo]::new($target); $null -ne $dir; $dir = $dir.Parent) {
        if (-not $dir.Exists -or ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Unsafe JBots installation path.'
        }
    }
    Assert-JBotsIdentity $target $version
    $scope = $null
    # The x64 helper uses the same registry view and AppId as JBots Inno Setup.
    foreach ($hive in 'HKCU:', 'HKLM:') {
        $key = "$hive\Software\Microsoft\Windows\CurrentVersion\Uninstall\com.jbots.desktop_is1"
        $entry = Get-ItemProperty -LiteralPath $key -ErrorAction SilentlyContinue
        if (-not $entry.InstallLocation -or -not [string]::Equals(
                $entry.InstallLocation.TrimEnd([char]'\'), $target, [StringComparison]::OrdinalIgnoreCase)) { continue }
        if ($scope -or $entry.UninstallString -notmatch '^"(.+\\unins[0-9]+\.exe)"$') {
            throw 'Ambiguous or invalid JBots Setup registration.'
        }
        $uninstaller = $Matches[1]
        if (-not [string]::Equals([IO.Path]::GetDirectoryName($uninstaller), $target,
                [StringComparison]::OrdinalIgnoreCase)) { throw 'Unexpected JBots uninstall path.' }
        foreach ($path in @($uninstaller, [IO.Path]::ChangeExtension($uninstaller, '.dat'))) {
            if (-not [IO.File]::Exists($path) -or
                ([IO.File]::GetAttributes($path) -band [IO.FileAttributes]::ReparsePoint)) {
                throw 'Invalid JBots Setup uninstall files.'
            }
        }
        $scope = if ($hive -eq 'HKCU:') { '/CURRENTUSER' } else { '/ALLUSERS' }
    }
    if ([bool]$installer -ne [bool]$scope -or
        (-not $installer -and [IO.Directory]::GetFiles($target, 'unins*.dat').Length)) {
        throw 'The JBots update does not match the installation type.'
    }
    return $scope
}

# Re-check exact staged bytes after the old process exits, before moving it.
function Assert-JBotsPayload {
    if ([IO.File]::GetAttributes($staged) -band [IO.FileAttributes]::ReparsePoint) { throw 'Unexpected staged link.' }
    Assert-JBotsIdentity $staged $env:OBF_UPDATE_VERSION
    $zip = [IO.Compression.ZipArchive]::new($installerHandle, [IO.Compression.ZipArchiveMode]::Read, $true)
    try {
        $files = @{}
        foreach ($file in (Get-ChildItem -LiteralPath $staged -Force -Recurse)) {
            if ($file.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Unexpected staged link.' }
            if (-not $file.PSIsContainer) { $files.Add($file.FullName, $true) }
        }
        foreach ($entry in $zip.Entries) {
            if (-not $entry.Name) { continue }
            $path = [IO.Path]::GetFullPath([IO.Path]::Combine($stage, $entry.FullName))
            if (-not $files.ContainsKey($path)) { throw 'Missing staged file.' }
            $files.Remove($path)
            $stream = $entry.Open()
            try { $expected = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash }
            finally { $stream.Dispose() }
            if ($expected -ne (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash) {
                throw 'A staged JBots file changed before installation.'
            }
        }
        if ($files.Count) { throw 'Unexpected staged files.' }
    } finally { $zip.Dispose() }
}

function Start-UpdatedApplication {
    $launch = @{
        FilePath = (Join-Path $target $exe)
        WorkingDirectory = $target
    }
    if ($restartArguments) { $launch.ArgumentList = $restartArguments }
    $app = Start-Process @launch -PassThru
    $startupWait = if ($jbots) { 10000 } else { 2000 }
    if ($app.WaitForExit($startupWait) -and ($jbots -or $app.ExitCode -ne 0)) {
        throw "The updated application exited with code $($app.ExitCode)."
    }
}

if ($jbots) {
    try { $scope = Get-JBotsInstallScope $env:OBF_UPDATE_CURRENT }
    catch {
        [IO.File]::WriteAllText((Join-Path $stage 'handoff-error'), $_.Exception.Message)
        throw
    }
}
[IO.File]::WriteAllText((Join-Path $stage 'ready'), 'ready')
try {
    if (-not $parent.WaitForExit(60000)) {
        throw 'The application did not exit. The update can be retried.'
    }
    $lock = [System.IO.File]::Open($env:OBF_UPDATE_LOCK, 'OpenOrCreate', 'ReadWrite', 'None')
    if ($jbots) {
        if ((Get-JBotsInstallScope $env:OBF_UPDATE_CURRENT) -ne $scope) {
            throw 'The JBots installation scope changed before the update.'
        }
        if ((Get-FileHash -InputStream $installerHandle -Algorithm SHA256).Hash -ne $env:JBOTS_UPDATE_SHA256) {
            throw 'The JBots package changed before installation.'
        }
        $installerHandle.Position = 0
    } else {
        $installed = Get-Content -LiteralPath (Join-Path $target 'openbitfun-package.json') -Raw | ConvertFrom-Json
        if ($installed.version -ne $env:OBF_UPDATE_CURRENT) {
            throw 'The installed version changed before the update could be applied.'
        }
    }
    if ($installer) {
        $arguments = '/SP- /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /RESTARTEXITCODE=3010 /DIR="' + $target + '"'
        if ($jbots) { $arguments += ' ' + $scope }
        $setup = Start-Process -FilePath $installer -ArgumentList $arguments -Wait -PassThru
        if ($setup.ExitCode -eq 3010) {
            $result.rebootRequired = $true
            if ($jbots) { $result.errorCode = 'rebootRequired' }
        } elseif ($setup.ExitCode -ne 0) {
            $name = if ($jbots) { 'JBots' } else { 'OpenBitFun' }
            throw "$name Setup exited with code $($setup.ExitCode)."
        } else {
            if ($jbots) {
                $result.errorCode = 'repair'
                if ((Get-JBotsInstallScope $env:OBF_UPDATE_VERSION) -ne $scope) {
                    throw 'JBots Setup did not preserve the installation scope.'
                }
            } else {
                $updated = Get-Content -LiteralPath (Join-Path $target 'openbitfun-package.json') -Raw | ConvertFrom-Json
                if ($updated.version -ne $env:OBF_UPDATE_VERSION) {
                    throw 'OpenBitFun Setup completed without updating this installation.'
                }
            }
            if ($jbots) { $result.errorCode = 'restartFailed' }
            Start-UpdatedApplication
        }
    } else {
        if ($jbots) { Assert-JBotsPayload }
        [System.IO.Directory]::Move($target, $backup)
        $keepBackup = $jbots
        $published = $false
        try {
            [System.IO.Directory]::Move($staged, $target)
            $published = $true
            if ($jbots) { $result.errorCode = 'restartFailed' }
            Start-UpdatedApplication
            if ($jbots) { $result.backup = $backup }
        } catch {
            if ($published -and [System.IO.Directory]::Exists($target)) {
                [System.IO.Directory]::Move($target, $staged)
            }
            [System.IO.Directory]::Move($backup, $target)
            $keepBackup = $false
            throw
        }
    }
    $result.success = $true
    if ($jbots -and -not $result.rebootRequired) { $result.Remove('errorCode') }
} catch {
    $result.error = $_.Exception.Message
    if ([System.IO.Directory]::Exists($backup)) {
        $result.error += "; recovery copy retained at $backup"
        if ($jbots) {
            $result.errorCode = 'restoreBackup'
            $result.backup = $backup
        }
    }
} finally {
    if ($installerHandle) { $installerHandle.Dispose() }
    if ($lock) { $lock.Dispose() }
    $receiptTemp = $receipt + '.' + $PID + '.tmp'
    try {
        [System.IO.File]::WriteAllText($receiptTemp, ($result | ConvertTo-Json -Compress),
            (New-Object System.Text.UTF8Encoding($false)))
        if ([System.IO.File]::Exists($receipt)) {
            [System.IO.File]::Replace($receiptTemp, $receipt, $null)
        } else {
            [System.IO.File]::Move($receiptTemp, $receipt)
        }
    } catch {
        # A missing receipt must not prevent a recovered app from relaunching.
    } finally {
        if (-not $keepBackup -and ($result.success -or -not [System.IO.Directory]::Exists($backup))) {
            Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
}
if (-not $result.success -and $parent.HasExited -and -not [System.IO.Directory]::Exists($backup)) {
    # After Setup commits, never mistake a failed candidate for the old app.
    if ($jbots) {
        try {
            if ((Get-JBotsInstallScope $env:OBF_UPDATE_CURRENT) -ne $scope) { return }
        } catch { return }
    }
    $runner = Join-Path $target $exe
    if ([System.IO.File]::Exists($runner)) {
        $launch = @{FilePath = $runner; WorkingDirectory = $target}
        if ($restartArguments) { $launch.ArgumentList = $restartArguments }
        Start-Process @launch
    }
}
