<#
.SYNOPSIS
Prepare disposable copies of two setup releases from their independently verified receipts.
.DESCRIPTION
In each interactive fixture profile, choose a new work directory on the installation volume.
Supply the JSON receipts emitted by tests/windows-delivery/release.py --receipt for the two
signed releases. Keep the original inputs read-only and give each profile its own writable directory.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateSet('user','system')][string]$Scope,
    [Parameter(Mandatory)][string]$PreviousSetup, [Parameter(Mandatory)][string]$PreviousReceipt,
    [Parameter(Mandatory)][string]$TargetSetup, [Parameter(Mandatory)][string]$TargetReceipt,
    [Parameter(Mandatory)][string]$WorkDirectory, [switch]$DisposableMachine,
    [string]$PreviousVersion='0.1.0-rc.1', [string]$TargetVersion='0.1.0'
)
$ErrorActionPreference = 'Stop'
$Scope = $Scope.ToLowerInvariant()
. (Join-Path $PSScriptRoot 'LifecycleState.ps1')
$sid = Assert-LifecycleToken $DisposableMachine $Scope -Preparing

function Read-VerifiedInput([string]$Setup, [string]$Receipt, [string]$Version) {
    $source = (Get-Item -Force -LiteralPath $Setup).FullName
    Assert-PlainLocation $source
    Assert-PlainLocation $Receipt
    $r = Read-RunJson $Receipt
    if ($r.version -cne $Version -or $r.source_commit -cnotmatch '\A[a-f0-9]{40}\z' -or
        $r.setup_sha256 -cnotmatch '\A[a-f0-9]{64}\z' -or $r.setup_size -le 0) {
        throw "Invalid independent release receipt: $Receipt"
    }
    if ((Get-Item -LiteralPath $source).Length -ne $r.setup_size -or
        (Get-FileHash -LiteralPath $source).Hash -ine $r.setup_sha256) { throw 'Setup differs from verified release receipt.' }
    $names = @($r.installed.PSObject.Properties.Name)
    if ($names.Count -ne $payloadNames.Count) { throw 'Incorrect installed receipt member count.' }
    foreach ($n in $payloadNames) {
        $f = $r.installed.PSObject.Properties[$n]
        if ($n -cnotin $names -or !$f -or $f.Value.sha256 -cnotmatch '\A[0-9a-f]{64}\z' -or $f.Value.size -le 0) {
            throw "Invalid installed receipt entry: $n"
        }
    }
    return [ordered]@{ version=$r.version; source_commit=$r.source_commit; setup_sha256=$r.setup_sha256
        setup_size=$r.setup_size; installed=$r.installed; receipt_sha256=(Get-FileHash -LiteralPath $Receipt).Hash.ToLowerInvariant() }
}

$previous = Read-VerifiedInput $PreviousSetup $PreviousReceipt $PreviousVersion
$target = Read-VerifiedInput $TargetSetup $TargetReceipt $TargetVersion
if ($previous.version -ceq $target.version -or $previous.setup_sha256 -ceq $target.setup_sha256) {
    throw 'Use two distinct verified releases.'
}
$work = [IO.Path]::GetFullPath($WorkDirectory)
Assert-PlainLocation $work
if (Test-Path -LiteralPath $work) { throw 'Use a fresh, unused scope-specific work directory.' }
foreach ($scopeName in 'user','system') {
    $appRoot = (Get-LifecycleLayout $scopeName).Root
    if ($work -ieq $appRoot -or $work.StartsWith($appRoot+'\',[StringComparison]::OrdinalIgnoreCase)) {
        throw 'The test work directory must be outside the application directories.'
    }
}
[void][IO.Directory]::CreateDirectory($work)
foreach ($item in @(@('previous',$PreviousSetup,$previous),@('target',$TargetSetup,$target))) {
    $dir = [IO.Directory]::CreateDirectory((Join-Path $work ('downloads\'+$item[0]))).FullName
    $copy = Join-Path $dir 'riverswarm-setup.exe'
    [IO.File]::Copy((Get-Item -LiteralPath $item[1]).FullName,$copy)
    if ((Get-FileHash -LiteralPath $copy).Hash -ine $item[2].setup_sha256) { throw 'Disposable download copy mismatch.' }
    Write-Output "$($item[0]) setup: $copy"
}
Write-RunJson (Join-Path $work 'fixture.json') ([ordered]@{ format=1; scope=$Scope; owner=$sid
    probe_id=[guid]::NewGuid().ToString('N'); previous=$previous; target=$target })
Write-Output "Prepared verified $($previous.version) and $($target.version) inputs for $Scope."
