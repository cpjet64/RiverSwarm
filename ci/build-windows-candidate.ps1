. (Join-Path $PSScriptRoot 'windows-tools.ps1')
$root = Split-Path -Parent $PSScriptRoot
Set-Location -LiteralPath $root
$version = Invoke-RiverPython ci/windows_candidate.py preflight
if ($LASTEXITCODE -ne 0 -or -not $version) { throw 'Candidate qualification failed.' }
if (-not $env:CURTPME_SIGNER_URL -or -not $env:CURTPME_SIGNER_TOKEN) { throw 'Protected signer unavailable.' }
$commit = $env:CI_COMMIT_SHA
$output = Join-Path $root 'dist/windows-release'
$null = New-Item -ItemType Directory -Path $output -ErrorAction Stop
$scratch = Join-Path $root ".ci-cache/release-$($env:CI_JOB_ID)"
$null = New-Item -ItemType Directory -Path $scratch -ErrorAction Stop
$env:CARGO_TARGET_DIR = Join-Path $scratch 'target'
$stage = Join-Path $scratch 'stage'
$policy = Join-Path $root 'ci/signing'
$pack = Join-Path $root 'packaging/windows'
& cargo fmt --all --check
if ($LASTEXITCODE -ne 0) { throw 'Formatting failed.' }
& cargo clippy --locked --all-targets --features windows-desktop -- -D warnings
if ($LASTEXITCODE -ne 0) { throw 'Windows clippy failed.' }
& cargo test --locked --all-targets --features windows-desktop
if ($LASTEXITCODE -ne 0) { throw 'Windows Rust tests failed.' }
foreach ($suite in @('tests','tests/windows-delivery','ci/signing/tests','ci/diagnostics/tests')) {
    Invoke-RiverPython -Arguments @('-m','unittest','discover','-s',$suite,'-p','test_*.py')
    if ($LASTEXITCODE -ne 0) { throw "Windows tests failed in $suite." }
}
Invoke-ReleaseScript "$policy/tests/catalog.tests.ps1" @{}
Invoke-ReleaseScript "$pack/tests/test-packaging.ps1" @{}
& cargo build --locked --release --bins --features windows-desktop
if ($LASTEXITCODE -ne 0) { throw 'Windows release build failed.' }
Invoke-ReleaseScript "$pack/stage.ps1" @{
    Version=$version; BinaryDirectory=(Join-Path $env:CARGO_TARGET_DIR 'release'); Destination=$stage
}
foreach ($exe in @('riverswarm.exe','riverswarm-desktop.exe','updater/riverswarm-update.exe')) {
    $installed = Join-Path $stage "installed/$exe"
    $portable = Join-Path $stage "portable/$exe"
    if ((Get-FileHash -LiteralPath $installed).Hash -ne (Get-FileHash -LiteralPath $portable).Hash) {
        throw 'Staged Windows executable pair differs before signing.'
    }
    Invoke-ReleaseScript "$policy/sign-file.ps1" @{Path=$installed}
    Copy-Item -LiteralPath $installed -Destination $portable -Force -ErrorAction Stop
}
foreach ($kind in @('installed','portable')) {
    $payload = Join-Path $stage $kind
    Invoke-ReleaseScript "$pack/manifest.ps1" @{
        Version=$version; PayloadDirectory=$payload; Kind=$kind; SourceCommit=$commit
    }
    Invoke-ReleaseScript "$policy/sign-catalog.ps1" @{
        Path="$payload/riverswarm-package.json"; Catalog="$payload/riverswarm-package.cat"
    }
}
Invoke-ReleaseScript "$pack/package.ps1" @{Version=$version; Stage=$stage; OutputDirectory=$output}
$base = Join-Path $output "RiverSwarm-$version-windows-x64"
Invoke-ReleaseScript "$policy/sign-file.ps1" @{Path="$base-setup.exe"}
foreach ($suffix in @('-setup.exe','.zip')) {
    Invoke-ReleaseScript "$policy/sign-catalog.ps1" @{Path="$base$suffix"; Catalog="$base$suffix.cat"}
}
Invoke-RiverPython ci/windows_candidate.py record
if ($LASTEXITCODE -ne 0) { throw 'Creating candidate provenance failed.' }
Invoke-ReleaseScript "$policy/sign-catalog.ps1" @{
    Path="$output/candidate-record.json"; Catalog="$output/candidate-record.json.cat"
}
Invoke-ReleaseScript "$PSScriptRoot/verify-windows-release.ps1" @{
    Directory=$output; Version=$version; SourceCommit=$commit
}
