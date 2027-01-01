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
