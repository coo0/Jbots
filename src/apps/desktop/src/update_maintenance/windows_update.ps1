$ErrorActionPreference = 'Stop'
$stage = $env:OBF_UPDATE_STAGE
$target = $env:OBF_UPDATE_TARGET
$backup = Join-Path $stage 'previous'
$jbots = [bool]$env:JBOTS_UPDATE_ARCHIVE
$root = if ($jbots) { 'JBots' } else { 'OpenBitFun' }
$exe = if ($jbots) { 'jbots-desktop.exe' } else { 'openbitfun-desktop.exe' }
$staged = Join-Path $stage $root
$keepBackup = $false
$receipt = $env:OBF_UPDATE_RECEIPT
$installer = $env:OBF_UPDATE_INSTALLER
$restartArguments = $env:OBF_UPDATE_ARGUMENTS
$result = @{version = $env:OBF_UPDATE_VERSION; success = $false; error = $null; rebootRequired = $false}
$parent = Get-Process -Id ([int]$env:OBF_UPDATE_PARENT)
# Acquire the process handle before asking the application to exit.
$null = $parent.Handle
[System.IO.FileStream]$installerHandle = $null
if ($jbots) {
    if ($installer -or $env:JBOTS_UPDATE_SHA256 -notmatch '^[0-9a-f]{64}$') { throw 'Invalid JBots handoff.' }
    Add-Type -AssemblyName System.IO.Compression
    $restartArguments = $null
    $installerHandle = [System.IO.File]::Open($env:JBOTS_UPDATE_ARCHIVE, 'Open', 'Read', 'Read')
} elseif ($installer) {
    $installerHandle = [System.IO.File]::Open($installer, 'Open', 'Read', 'Read')
}
[System.IO.File]::WriteAllText((Join-Path $stage 'ready'), 'ready')
$lock = $null

# Re-check the exact staged bytes after the old process exits, before moving it.
function Assert-JBotsPayload {
    if ($installed.bundleId -cne 'com.jbots.desktop' -or $installed.executable -cne $exe -or
        $installed.productId -cne 'jbots' -or $installed.dataNamespace -cne 'jbots' -or
        [IO.Directory]::GetFiles($target, 'unins*.dat').Length -or
        ([IO.File]::GetAttributes($target) -band [IO.FileAttributes]::ReparsePoint) -or
        ([IO.File]::GetAttributes($staged) -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Not a JBots portable installation.'
    }
    if ((Get-FileHash -InputStream $installerHandle -Algorithm SHA256).Hash -ne $env:JBOTS_UPDATE_SHA256) {
        throw 'The JBots ZIP changed before installation.'
    }
    $installerHandle.Position = 0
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

try {
    if (-not $parent.WaitForExit(60000)) {
        throw 'The application did not exit. The update can be retried.'
    }
    $lock = [System.IO.File]::Open($env:OBF_UPDATE_LOCK, 'OpenOrCreate', 'ReadWrite', 'None')
    $installed = Get-Content -LiteralPath (Join-Path $target 'openbitfun-package.json') -Raw | ConvertFrom-Json
    if ($installed.version -ne $env:OBF_UPDATE_CURRENT) {
        throw 'The installed version changed before the update could be applied.'
    }
    if ($installer) {
        # Inno Setup restores the previous install scope and uninstall registration.
        $arguments = '/SP- /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /RESTARTEXITCODE=3010 /DIR="' + $target + '"'
        $setup = Start-Process -FilePath $installer -ArgumentList $arguments -Wait -PassThru
        if ($setup.ExitCode -eq 3010) {
            $result.rebootRequired = $true
        } elseif ($setup.ExitCode -ne 0) {
            throw "OpenBitFun Setup exited with code $($setup.ExitCode)."
        } else {
            $updated = Get-Content -LiteralPath (Join-Path $target 'openbitfun-package.json') -Raw | ConvertFrom-Json
            if ($updated.version -ne $env:OBF_UPDATE_VERSION) {
                throw 'OpenBitFun Setup completed without updating this installation.'
            }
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
} catch {
    $result.error = $_.Exception.Message
    if ([System.IO.Directory]::Exists($backup)) {
        $result.error += "; recovery copy retained at $backup"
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
    $runner = Join-Path $target $exe
    if ([System.IO.File]::Exists($runner)) {
        $launch = @{FilePath = $runner; WorkingDirectory = $target}
        if ($restartArguments) { $launch.ArgumentList = $restartArguments }
        Start-Process @launch
    }
}
