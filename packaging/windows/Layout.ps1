# These exact release paths are owned by RiverSwarm. VM and operator files live outside this list.
$payloadPaths = @('riverswarm.exe','riverswarm-desktop.exe','updater/riverswarm-update.exe')
$manifestName = 'riverswarm-package.json'
$catalogName = 'riverswarm-package.cat'
$utf8 = [Text.UTF8Encoding]::new($false)

function Assert-ReleaseVersion([string]$SemVer) {
    $pattern = '\A(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?\z'
    $m = [regex]::Match($SemVer, $pattern)
    if (!$m.Success -or $SemVer.Length -gt 128) { throw "Expected a SemVer up to 128 characters: $SemVer" }
    foreach ($id in $m.Groups[4].Value.Split('.')) {
        if ($id -cmatch '^0[0-9]+$') { throw "Noncanonical numeric prerelease identifier: $id" }
    }
    foreach ($i in 1..3) {
        [uint64]$number = 0
        if (![uint64]::TryParse($m.Groups[$i].Value, [ref]$number)) { throw 'SemVer core exceeds uint64.' }
    }
}

function Assert-PlainPath([string]$Path) {
    $entry = Get-Item -LiteralPath $Path -Force -ErrorAction Stop
    if ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Unexpected link: $Path" }
    return $entry
}

function Get-PayloadPaths([string]$Root) {
    $rootItem = Assert-PlainPath $Root
    if (!$rootItem.PSIsContainer) { throw "Expected payload directory: $Root" }
    foreach ($item in Get-ChildItem -LiteralPath $rootItem.FullName -Force) {
        $entry = Assert-PlainPath $item.FullName
        if (!$entry.PSIsContainer) { $entry.Name; continue }
        if ($entry.Name -cne 'updater') { throw "Unexpected payload directory: $($entry.Name)" }
        foreach ($child in Get-ChildItem -LiteralPath $entry.FullName -Force) {
            $asset = Assert-PlainPath $child.FullName
            if ($asset.PSIsContainer) { throw "Unexpected nested directory: $($asset.FullName)" }
            "updater/$($asset.Name)"
        }
    }
}

function Assert-FileSet([string[]]$Actual, [string[]]$Expected) {
    if ($Actual.Count -ne $Expected.Count -or @($Actual | Where-Object { $_ -cnotin $Expected }).Count -or
        @($Expected | Where-Object { $_ -cnotin $Actual }).Count) {
        throw "Unexpected package file list: $($Actual -join ', ')"
    }
}

function Assert-X64Executable([string]$Path) {
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($Path))
    try {
        if ($reader.ReadUInt16() -ne 0x5a4d) { throw "Missing PE header: $Path" }
        $reader.BaseStream.Position = 60
        $reader.BaseStream.Position = $reader.ReadInt32()
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
            throw "Expected AMD64 Windows executable: $Path"
        }
    } finally { $reader.Dispose() }
}

function Assert-PayloadManifest([string]$Directory, [string]$Version, [string]$Kind, [string]$SourceCommit) {
    Assert-FileSet @(Get-PayloadPaths $Directory) ($payloadPaths + $manifestName + $catalogName)
    $data = [IO.File]::ReadAllText((Join-Path $Directory $manifestName)) | ConvertFrom-Json
    if ($data.format -ne 1 -or $data.product -cne 'RiverSwarm' -or $data.kind -cne $Kind -or
        $data.version -cne $Version -or $data.arch -cne 'x64' -or $data.project_id -ne 337 -or
        $data.source_commit -cnotmatch '\A[0-9a-f]{40}\z' -or ($SourceCommit -and $data.source_commit -cne $SourceCommit)) {
        throw 'Incorrect release identity in the payload manifest.'
    }
    Assert-FileSet @($data.files | ForEach-Object { $_.path }) $payloadPaths
    $byPath = @{}
    foreach ($entry in $data.files) {
        if ($byPath.ContainsKey($entry.path)) { throw "Duplicate manifest path: $($entry.path)" }
        $actual = (Get-FileHash -LiteralPath (Join-Path $Directory $entry.path) -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actual -cne $entry.sha256) { throw "Digest mismatch: $($entry.path)" }
        $byPath[$entry.path] = $actual
    }
    return $data
}
