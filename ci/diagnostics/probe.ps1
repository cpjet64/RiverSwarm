[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../..')).Path
if ($env:OS -ne 'Windows_NT' -or $env:GITLAB_CI -ne 'true' -or $env:CI_PROJECT_ID -ne '337' -or
    $env:CI_PROJECT_PATH -ne 'cpjet64/riverswarm' -or $env:CI_RUNNER_ID -ne '15' -or
    $env:CI_PROJECT_VISIBILITY -ne 'private' -or
    $env:CI_COMMIT_REF_PROTECTED -ne 'true' -or $env:CI_PIPELINE_SOURCE -ne 'push' -or
    $env:CI_COMMIT_BRANCH -ne 'main' -or $env:CI_COMMIT_REF_NAME -ne 'main' -or
    $env:CI_JOB_NAME -ne 'windows-catalog-diagnostic' -or $env:CI_JOB_MANUAL -ne 'true' -or
    $env:CI_COMMIT_SHA -cnotmatch '^[a-f0-9]{40}$' -or !$env:CI_PROJECT_DIR -or
    (Resolve-Path -LiteralPath $env:CI_PROJECT_DIR).Path -ne $root) {
    throw 'Catalog diagnostics require an explicitly started protected RiverSwarm main job.'
}
$head = & git -C $root rev-parse HEAD
if ($LASTEXITCODE -ne 0 -or $head -cne $env:CI_COMMIT_SHA) { throw 'Unexpected diagnostic checkout.' }
. (Join-Path $root 'ci/signing/common.ps1')
$cache = Join-Path $root '.ci-cache'
$scratch = Join-Path $cache 'catalog-diagnostic'
if ((Test-Path -LiteralPath $cache) -or (Test-Path -LiteralPath (Join-Path $root 'dist'))) {
    throw 'The diagnostic requires a fresh job checkout.'
}
$memberDir = (New-Item -ItemType Directory -Path (Join-Path $scratch 'member') -ErrorAction Stop).FullName
$memberName = 'probe.json.bin'
$member = Join-Path $memberDir $memberName
$json = '{"purpose":"RiverSwarm Windows catalog interoperability diagnostic","schema":1}' + [char]10
[IO.File]::WriteAllBytes($member, [Text.Encoding]::ASCII.GetBytes($json))
$hash = (Get-FileHash -LiteralPath $member -Algorithm SHA256).Hash
if ($hash -ne '2849fd708ddf399f91e6f18011ba2f3c895be7ef2068563756ab75f2eccbf0de') {
    throw 'Unexpected diagnostic fixture bytes.'
}
$catalog = Join-Path $scratch 'release.cat'
$null = New-FileCatalog -CatalogVersion 2.0 -CatalogFilePath $catalog -Path $memberDir -ErrorAction Stop
Assert-CatalogContents $catalog $memberDir $memberName $hash
& (Join-Path $root 'ci/signing/sign-file.ps1') -Path $catalog -CaptureRejectedCatalog
Assert-RiverPublisher $catalog
Assert-CatalogContents $catalog $memberDir $memberName $hash
Write-Host 'The fixed Windows catalog passed publisher, timestamp and member verification.'
