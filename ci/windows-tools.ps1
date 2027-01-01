Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Invoke-ReleaseScript {
    param([string]$Path, [hashtable]$Parameters)
    $global:LASTEXITCODE = 0
    & $Path @Parameters
    if (-not $? -or $LASTEXITCODE -ne 0) { throw "Release tool failed: $([IO.Path]::GetFileName($Path))" }
}

function Invoke-RiverPython {
    param([Parameter(ValueFromRemainingArguments)][string[]]$Arguments)
    $python = Get-Command -Name py.exe -CommandType Application -ErrorAction SilentlyContinue |
        Select-Object -First 1
    if ($python) {
        & $python.Source -3 -B @Arguments
    } else {
        $python = Get-Command -Name python.exe -CommandType Application -ErrorAction Stop |
            Select-Object -First 1
        & $python.Source -B @Arguments
    }
}

function Test-ReleaseStorageFailure([Exception]$Exception) {
    for ($errorDetail = $Exception; $errorDetail; $errorDetail = $errorDetail.InnerException) {
        if (($errorDetail.HResult -band 0xffff) -in @(39,112,1816)) { return $true }
    }
    return $false
}

function Use-PinnedWix {
    param([string]$Scratch, [scriptblock]$Action)
    $dir = Join-Path $Scratch ([Guid]::NewGuid().ToString('N'))
    $null = New-Item -ItemType Directory -Path $dir -ErrorAction Stop
    $zip = Join-Path $dir 'wix-tool.zip'
    $url = 'https://api.nuget.org/v3-flatcontainer/wixtoolset.sdk/5.0.2/wixtoolset.sdk.5.0.2.nupkg'
    $retain = $false
    try {
        Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $zip -TimeoutSec 120 -MaximumRedirection 0
        $sha = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash
        if ($sha -ne 'E0F1F6003BABB38772E5791B0F41705DD324C74DCED9DA5F6E67D20A411867D8') {
            throw 'WiX distribution digest differs from the pinned 5.0.2 release.'
        }
        $files = Join-Path $dir 'files'
        Expand-Archive -LiteralPath $zip -DestinationPath $files -ErrorAction Stop
        # WiX's SDK ships a .NET Framework CLI that runs on the Windows runner without dotnet.
        $binary = Join-Path $files 'tools/net472/x64/wix.exe'
        if (-not (Test-Path -LiteralPath $binary -PathType Leaf)) { throw 'Pinned WiX is incomplete.' }
        & $Action $binary
    } catch {
        $retain = Test-ReleaseStorageFailure $_.Exception
        throw
    } finally {
        if (-not $retain) {
            $parent = (Get-Item -LiteralPath $dir).Parent.FullName
            if ($parent -ne (Get-Item -LiteralPath $Scratch).FullName) { throw 'Unexpected WiX scratch path.' }
            Remove-Item -LiteralPath $dir -Recurse -Force
        }
    }
}
