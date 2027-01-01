$ErrorActionPreference = 'Stop'
$image = $env:RIVERSWARM_RETIRING
$expected = $env:RIVERSWARM_DIGEST
$name = [IO.Path]::GetFileName($image)
$folder = [IO.Path]::GetDirectoryName($image)
if ($name -cnotmatch '^\.riverswarm-retired-[a-f0-9]{32}\.exe$' -or
    $expected -cnotmatch '^[a-f0-9]{64}$' -or
    [IO.Path]::GetFullPath($image) -cne $image -or
    [IO.Path]::GetFileName($folder) -cne 'RiverSwarm') { exit 1 }

function Confirm-RetiringSetup {
    if ([IO.File]::GetAttributes($image) -band [IO.FileAttributes]::ReparsePoint) { exit 2 }
    $hash = [Security.Cryptography.SHA256]::Create()
    $file = [IO.File]::OpenRead($image)
    try {
        $value = [BitConverter]::ToString($hash.ComputeHash($file)).Replace('-', '').ToLowerInvariant()
        if ($value -cne $expected) { exit 3 }
    } finally {
        $file.Dispose()
        $hash.Dispose()
    }
}

Confirm-RetiringSetup
[Console]::Out.WriteLine('ready')
for ($attempt = 0; $attempt -lt 100; $attempt++) {
    [Threading.Thread]::Sleep(150)
    try {
        Confirm-RetiringSetup
        [IO.File]::Delete($image)
        try { [IO.Directory]::Delete($folder, $false) } catch [IO.IOException] {}
        exit 0
    } catch [IO.IOException] {
        if (![IO.File]::Exists($image)) { exit 0 }
    } catch [UnauthorizedAccessException] {}
}
exit 4
