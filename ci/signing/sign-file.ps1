[CmdletBinding()]
param([Parameter(Mandatory)][string]$Path, [switch]$CaptureRejectedCatalog)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')

function Get-ProtectedSigningEndpoint {
    if ($env:GITLAB_CI -ne 'true' -or $env:CI_PROJECT_ID -notmatch '^\d+$' -or
        $env:CI_PROJECT_PATH -ne 'cpjet64/riverswarm' -or $env:CI_RUNNER_ID -notmatch '^\d+$' -or
        $env:CI_COMMIT_REF_PROTECTED -ne 'true' -or !$env:CI_COMMIT_REF_NAME -or
        $env:CI_COMMIT_SHA -notmatch '^[a-f0-9]{40}$' -or $env:CI_JOB_ID -notmatch '^\d+$' -or
        $env:CI_PIPELINE_ID -notmatch '^\d+$') {
        throw 'Signing requires the protected RiverSwarm ref and its assigned Windows signing runner.'
    }
    $origin = $null
    if (![uri]::TryCreate($env:CURTPME_SIGNER_URL, [UriKind]::Absolute, [ref]$origin) -or
        $origin.Scheme -ne 'https' -or $origin.UserInfo -or $origin.AbsolutePath -cne '/' -or
        $origin.Query -or $origin.Fragment) { throw 'Expected a protected HTTPS signer origin.' }
    # Pin the provisioned project, protected runner and normalized HTTPS origin.
    # A pipeline variable alone must never decide where its credential is sent.
    $authority = $origin.GetLeftPart([UriPartial]::Authority)
    $binding = '{0}|{1}|{2}|{3}' -f $env:CI_PROJECT_PATH.ToLowerInvariant(), $env:CI_PROJECT_ID, $env:CI_RUNNER_ID, $authority
    $hasher = [Security.Cryptography.SHA256]::Create()
    try { $pin = [BitConverter]::ToString($hasher.ComputeHash([Text.Encoding]::UTF8.GetBytes($binding))).Replace('-','') }
    finally { $hasher.Dispose() }
    if ($pin -ne '2eaaacfd51d56bee9d6ebd40706100523ad5ce733ee6d149b7eb39e566d23aa7' -or
        [string]::IsNullOrWhiteSpace($env:CURTPME_SIGNER_TOKEN)) {
        throw 'The configured protected CurtPME signer endpoint and authentication are required.'
    }
    return [uri]::new($origin, '/v1/sign/windows-authenticode')
}

function Invoke-Signer($File, [string]$Destination, [string]$Digest, [uri]$Endpoint) {
    $request = [Net.HttpWebRequest]::Create($Endpoint)
    $request.Method = 'POST'
    $request.Proxy = $null
    $request.AllowAutoRedirect = $false
    $request.AllowWriteStreamBuffering = $false
    $request.Timeout = 600000
    $request.ReadWriteTimeout = 600000
    $request.ContentType = 'application/octet-stream'
    $request.ContentLength = $File.Length
    $request.Headers['Authorization'] = 'Bearer ' + $env:CURTPME_SIGNER_TOKEN
    $request.Headers['X-CurtPME-Project'] = $env:CI_PROJECT_PATH
    $request.Headers['X-CurtPME-Ref'] = $env:CI_COMMIT_REF_NAME
    $request.Headers['X-CurtPME-Commit'] = $env:CI_COMMIT_SHA
    $request.Headers['X-CurtPME-Pipeline'] = $env:CI_PIPELINE_ID
    $request.Headers['X-CurtPME-Job'] = $env:CI_JOB_ID
    $request.Headers['X-CurtPME-Artifact-SHA256'] = $Digest
    $request.Headers['X-CurtPME-Artifact-Name'] = $File.Name
    $request.Headers['X-CurtPME-Package-Identity'] = "$($File.Name)@sha256:$Digest"
    try {
        $source = $File.OpenRead()
        try {
            $stream = $request.GetRequestStream()
            try { $source.CopyTo($stream) } finally { $stream.Dispose() }
        } finally { $source.Dispose() }
        $response = $request.GetResponse()
        try {
            $audit = $response.Headers['X-CurtPME-Audit-Id']
            if ([int]$response.StatusCode -ne 200 -or $response.ContentType -ne 'application/octet-stream' -or
                $response.ContentLength -le 0 -or $response.ContentLength -gt ($File.Length + 32MB) -or
                $audit -notmatch '^audit-[a-f0-9]{32}$') { throw 'The signer returned an invalid release receipt.' }
            $destinationStream = [IO.File]::Open($Destination, 'CreateNew', 'Write', 'None')
            try {
                $response.GetResponseStream().CopyTo($destinationStream)
                if ($destinationStream.Length -ne $response.ContentLength) { throw 'Incomplete signer response.' }
            } finally { $destinationStream.Dispose() }
            return $audit
        } finally { $response.Dispose() }
    } catch [Net.WebException] {
        $http = $_.Exception.Response
        if ($http) {
            try { throw "CurtPME signer returned HTTP $([int]$http.StatusCode). Check protected authorization and service health." }
            finally { $http.Dispose() }
        }
        throw "CurtPME signer transport failed ($($_.Exception.Status))."
    } finally { $request.Abort() }
}

$endpoint = Get-ProtectedSigningEndpoint
$file = Get-RiverFile $Path
if ($CaptureRejectedCatalog) {
    # Get-ProtectedSigningEndpoint has already bound this project and runner.
    $probe = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../../.ci-cache/catalog-diagnostic/release.cat'))
    if ($env:CI_JOB_NAME -cne 'windows-catalog-diagnostic' -or $env:CI_PIPELINE_SOURCE -cne 'push' -or
        $env:CI_COMMIT_BRANCH -cne 'main' -or $env:CI_COMMIT_REF_NAME -cne 'main' -or $file.FullName -ne $probe) {
        throw 'Rejected catalog capture requires the fixed fixture in the protected diagnostic job.'
    }
}
if ($file.Extension -notin '.exe','.dll','.msi','.cat' -or $file.Length -le 0 -or $file.Length -gt 1GB) {
    throw 'The CurtPME signer expects an EXE, DLL, MSI, or CAT up to 1 GiB.'
}
if ($file.Name -notmatch '^[A-Za-z0-9][A-Za-z0-9._+-]{0,179}$') { throw 'Unsupported artifact name.' }
$existing = Get-AuthenticodeSignature -LiteralPath $file.FullName
if ($existing.Status -ne 'NotSigned') {
    Assert-RiverPublisher $file.FullName
    Write-Host "Verified existing signed artifact $($file.Name)."
    return
}
$temporary = Join-Path $file.DirectoryName ('.sign-' + [guid]::NewGuid().ToString('N') + $file.Extension)
try {
    $lock = $file.Open([IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
    try {
        $digest = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        $audit = Invoke-Signer $file $temporary $digest $endpoint
        try { Assert-RiverPublisher $temporary }
        catch {
            if ($CaptureRejectedCatalog) {
                & (Join-Path $PSScriptRoot '../diagnostics/save-rejected-catalog.ps1') -ReturnedPath $temporary -Receipt $audit -InputSha256 $digest
            }
            throw
        }
    } finally { $lock.Dispose() }
    [IO.File]::Replace($temporary, $file.FullName, [Management.Automation.Language.NullString]::Value)
    Write-Host "Signed $($file.Name); SHA256 $((Get-FileHash -LiteralPath $file.FullName).Hash); receipt $audit"
} finally { [IO.File]::Delete($temporary) }
