# Native, unsigned source verification. No real guests, downloads of VM
# images, installation, signing service or elevation are needed here.
. (Join-Path $PSScriptRoot 'windows-tools.ps1')
if ([Environment]::OSVersion.Platform -ne 'Win32NT' -or
    $env:PROCESSOR_ARCHITECTURE -ne 'AMD64' -or -not [Environment]::Is64BitProcess) {
    throw 'Use a native Windows x64 shell.'
}
$root = Split-Path -Parent $PSScriptRoot
$target = Join-Path $root 'target'
$release = Join-Path $target 'release'
$desktop = Join-Path $release 'riverswarm-desktop.exe'

function Test-NativeSource {
    & cargo fmt --all --check
    if ($LASTEXITCODE) { throw 'Formatting failed.' }
    & cargo clippy --locked --all-targets --features windows-desktop -- -D warnings
    if ($LASTEXITCODE) { throw 'Windows clippy failed.' }
    & cargo test --locked --all-targets --features windows-desktop
    if ($LASTEXITCODE) { throw 'Windows Rust tests failed.' }
    foreach ($suite in @('tests','tests/windows-delivery','ci/signing/tests','ci/diagnostics/tests')) {
        Invoke-RiverPython -Arguments @('-m','unittest','discover','-s',$suite,'-p','test_*.py')
        if ($LASTEXITCODE) { throw "Windows tests failed in $suite." }
    }
    Invoke-ReleaseScript 'tests/guest-boot/Test-GuestHarness.ps1' @{}
    Invoke-ReleaseScript 'ci/signing/tests/catalog.tests.ps1' @{}
    Invoke-ReleaseScript 'packaging/windows/tests/test-packaging.ps1' @{}
    & cargo build --locked --release --bins --features windows-desktop
    if ($LASTEXITCODE) { throw 'Windows build failed.' }
}

function Test-WindowsApplications {
    $metadata = & cargo metadata --locked --no-deps --format-version 1
    if ($LASTEXITCODE) { throw 'Cannot read Cargo version.' }
    $version = ($metadata | ConvertFrom-Json).packages[0].version
    $reported = & (Join-Path $release 'riverswarm.exe') --version
    if ($LASTEXITCODE -or $reported -cne "RiverSwarm $version") { throw 'Wrong CLI version.' }
    $setup = Join-Path $release 'riverswarm-setup.exe'
    Invoke-RiverPython -Arguments @('tests/windows-delivery/setup_dialog.py','--stub',$setup,'--version',$version)
    if ($LASTEXITCODE) { throw 'Setup scope dialog failed.' }
    Invoke-RiverPython -Arguments @('tests/windows-delivery/session_startup.py','--application',$desktop)
    if ($LASTEXITCODE) { throw 'Desktop session startup failed.' }
    foreach ($suite in 'vm_desktop','desktop') {
        Invoke-RiverPython -Arguments @("tests/windows-delivery/$suite.py",'--executable',$desktop,'--version',$version)
        if ($LASTEXITCODE) { throw "Desktop acceptance failed in $suite." }
    }
}

$previous = $env:CARGO_TARGET_DIR
Push-Location -LiteralPath $root
try {
    $env:CARGO_TARGET_DIR = $target
    Test-NativeSource
    Test-WindowsApplications
    if ($env:GITLAB_CI -eq 'true') {
        $head = & git rev-parse HEAD
        if ($LASTEXITCODE -or $head -cne $env:CI_COMMIT_SHA) { throw 'CI checkout mismatch.' }
        [IO.File]::WriteAllText((Join-Path $root 'verified-source.sha'), $head)
    }
} finally {
    $env:CARGO_TARGET_DIR = $previous
    Pop-Location
}
