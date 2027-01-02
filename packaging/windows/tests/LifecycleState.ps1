# Public installation state inspected by the disposable Windows lifecycle tests.
$payloadNames = @('riverswarm.exe','riverswarm-desktop.exe','updater/riverswarm-update.exe','riverswarm-package.json','riverswarm-package.cat')
$setupName = 'riverswarm-setup.exe'
$lockName = '.riverswarm-session.lock'

function Get-LifecycleLayout([string]$Scope) {
    $userScope = $Scope -eq 'user'
    if (!$userScope -and $Scope -ne 'system') { throw 'Unknown setup scope.' }
    $local = [Environment]::GetFolderPath([Environment+SpecialFolder]::LocalApplicationData)
    if ($userScope) {
        $install = Join-Path $local 'Programs\RiverSwarm'
        $menu = [Environment]::GetFolderPath([Environment+SpecialFolder]::Programs)
        $shortcut = Join-Path $menu 'RiverSwarm.lnk'
        $hive = [Microsoft.Win32.RegistryHive]::CurrentUser
        $label = 'RiverSwarm (Current User)'
        $suffix = 'User'
        $dataRoot = $local
    } else {
        $install = Join-Path ([Environment]::GetFolderPath([Environment+SpecialFolder]::ProgramFiles)) 'RiverSwarm'
        $menu = [Environment]::GetFolderPath([Environment+SpecialFolder]::CommonPrograms)
        $shortcut = Join-Path $menu 'RiverSwarm (All Users).lnk'
        $hive = [Microsoft.Win32.RegistryHive]::LocalMachine
        $label = 'RiverSwarm (All Users)'
        $suffix = 'System'
        $dataRoot = [Environment]::GetFolderPath([Environment+SpecialFolder]::CommonApplicationData)
    }
    return [pscustomobject]@{ Scope=$Scope; Root=$install; Shortcut=$shortcut; Hive=$hive; DisplayName=$label
        Key="Software\Microsoft\Windows\CurrentVersion\Uninstall\RiverSwarm.$suffix"; Data=(Join-Path $dataRoot 'RiverSwarm') }
}

function Assert-LifecycleToken([bool]$Disposable, [string]$Scope, [switch]$Preparing) {
    if (!$Disposable -or [Environment]::OSVersion.Platform -ne 'Win32NT' -or ![Environment]::Is64BitProcess) {
        throw 'Use a disposable Windows x64 VM and its 64-bit interactive user shell.'
    }
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $whoami = Join-Path ([Environment]::SystemDirectory) 'whoami.exe'
    $rows = @(& $whoami /groups /fo csv /nh | ConvertFrom-Csv -Header Name,Type,Sid,Attributes)
    if ($LASTEXITCODE -ne 0) { throw 'Could not inspect the fixture token.' }
    $groups = @($rows | ForEach-Object Sid)
    $elevated = [Security.Principal.WindowsPrincipal]::new($identity).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    if ($identity.IsSystem -or 'S-1-5-4' -notin $groups -or (Get-Process -Id $PID).SessionId -eq 0) {
        throw 'An interactive fixture user is required.'
    }
    if (($Scope -eq 'user' -and ($elevated -or 'S-1-5-32-544' -in $groups -or 'S-1-16-8192' -notin $groups)) -or
        ($Scope -eq 'system' -and ('S-1-5-32-544' -notin $groups -or
            (!$Preparing -and (!$elevated -or 'S-1-16-12288' -notin $groups))))) {
        throw "Unexpected privilege level for the $Scope scope."
    }
    return $identity.User.Value
}

function Assert-PlainLocation([string]$Path) {
    $at = [IO.Path]::GetFullPath($Path)
    while ($at) {
        if ((Test-Path -LiteralPath $at) -and ((Get-Item -Force -LiteralPath $at).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Redirected fixture location: $at"
        }
        $at = [IO.Path]::GetDirectoryName($at)
    }
}

function Copy-LifecycleDownload([string]$Source, [string]$Destination, [string]$ExpectedHash) {
    Assert-PlainLocation $Source
    Assert-PlainLocation $Destination
    $copy = (Get-Item -LiteralPath $Source).CopyTo($Destination)
    # CopyTo inherits ReadOnly. Offline repair must be able to discard its own copy.
    if ($copy.IsReadOnly) { $copy.IsReadOnly = $false }
    if ((Get-FileHash -LiteralPath $Destination).Hash -ine $ExpectedHash) {
        throw 'Disposable download copy mismatch.'
    }
}

function Get-ListedFiles([string]$Root) {
    if (!(Test-Path -LiteralPath $Root)) { return }
    Assert-PlainLocation $Root
    $pending = [Collections.Generic.Stack[string]]::new()
    $pending.Push($Root)
    while ($pending.Count) {
        foreach ($entry in Get-ChildItem -LiteralPath $pending.Pop() -Force) {
            if ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Unexpected link: $($entry.FullName)" }
            if ($entry.PSIsContainer) { $pending.Push($entry.FullName) }
            else { $entry.FullName.Substring($Root.Length+1).Replace('\','/') }
        }
    }
}

function Read-LifecycleRegistration($Layout) {
    $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey($Layout.Hive, [Microsoft.Win32.RegistryView]::Registry64)
    try {
        $key = $base.OpenSubKey($Layout.Key)
        if (!$key) { return $null }
        try {
            $fields = [ordered]@{}
            foreach ($name in $key.GetValueNames() | Sort-Object) {
                $fields[$name] = [ordered]@{ kind=$key.GetValueKind($name).ToString()
                    value=$key.GetValue($name,$null,[Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames) }
            }
            return $fields
        } finally { $key.Dispose() }
    } finally { $base.Dispose() }
}

function Get-Snapshot($Layout) {
    $files = [ordered]@{}
    foreach ($name in @(Get-ListedFiles $Layout.Root | Sort-Object)) {
        $files[$name] = (Get-FileHash -LiteralPath (Join-Path $Layout.Root $name)).Hash.ToLowerInvariant()
    }
    $link = $null
    Assert-PlainLocation $Layout.Shortcut
    if (Test-Path -LiteralPath $Layout.Shortcut -PathType Leaf) {
        $shell = New-Object -ComObject WScript.Shell
        $shortcut = $shell.CreateShortcut($Layout.Shortcut)
        try { $link = [ordered]@{ target=$shortcut.TargetPath; arguments=$shortcut.Arguments
            sha256=(Get-FileHash -LiteralPath $Layout.Shortcut).Hash.ToLowerInvariant() } }
        finally { [void][Runtime.InteropServices.Marshal]::ReleaseComObject($shortcut)
            [void][Runtime.InteropServices.Marshal]::ReleaseComObject($shell) }
    }
    return [ordered]@{ files=$files; registration=(Read-LifecycleRegistration $Layout); shortcut=$link }
}

function Assert-Installed($Layout, $Receipt, $Snapshot) {
    foreach ($name in $payloadNames) {
        $expected = $Receipt.installed.PSObject.Properties[$name].Value
        if ($Snapshot.files[$name] -cne $expected.sha256) { throw "Installed receipt mismatch: $name" }
        $actualSize = (Get-Item -LiteralPath (Join-Path $Layout.Root $name)).Length
        if ($actualSize -ne $expected.size) { throw "Unexpected installed length: $name" }
    }
    if ($Snapshot.files[$setupName] -cne $Receipt.setup_sha256 -or !$Snapshot.files.Contains($lockName)) {
        throw 'Missing session lock or incorrect cached setup bytes.'
    }
    $r = $Snapshot.registration
    if (!$r -or $r.DisplayVersion.value -cne $Receipt.version -or $r.DisplayName.value -cne $Layout.DisplayName -or
        $r.InstallLocation.value.TrimEnd('\') -ine $Layout.Root -or !$Snapshot.shortcut -or
        $Snapshot.shortcut.target -ine (Join-Path $Layout.Root 'riverswarm-desktop.exe')) {
        throw "Incorrect $($Layout.Scope) registration or Start menu shortcut for $($Receipt.version)."
    }
    [void](Get-UninstallArgs $Layout $r)
}

function Get-UninstallArgs($Layout, $Registration) {
    $raw = [string]$Registration.UninstallString.value
    $m = [regex]::Match($raw.Trim(), '\A(?:"([^"]+)"|(\S+))\s+(.+)\z')
    $exe = $m.Groups[1].Value + $m.Groups[2].Value
    $arguments = @($m.Groups[3].Value.Trim() -split '\s+')
    if (!$m.Success -or $exe -ine (Join-Path $Layout.Root $setupName) -or
        ($arguments -join ' ') -notin @("--scope $($Layout.Scope) --uninstall", "--uninstall --scope $($Layout.Scope)")) {
        throw "Unexpected uninstall command in $($Layout.Key)."
    }
    return $arguments
}

function Assert-SameSnapshot($Expected, $Actual, [string]$Event) {
    $a = ConvertTo-Json -InputObject $Expected -Depth 12 -Compress
    $b = ConvertTo-Json -InputObject $Actual -Depth 12 -Compress
    if ($a -cne $b) { throw "Installation state changed during $Event." }
}

function Write-RunJson([string]$Path, $Data) {
    $json = ConvertTo-Json -InputObject $Data -Depth 12
    $stream = [IO.FileStream]::new($Path,[IO.FileMode]::CreateNew)
    try {
        $bytes = [Text.Encoding]::UTF8.GetBytes($json)
        $stream.Write($bytes,0,$bytes.Length)
    } finally { $stream.Dispose() }
}

function Read-RunJson([string]$Path) {
    return [IO.File]::ReadAllText($Path) | ConvertFrom-Json
}
