# Helpers for the release packager and the isolated MSI lifecycle fixture.
function Get-PackageGuid([string]$Family, [string]$Identity) {
    $hash = [Security.Cryptography.SHA256]::Create()
    try { $bytes = $hash.ComputeHash([Text.Encoding]::UTF8.GetBytes("$Family/$Identity")) }
    finally { $hash.Dispose() }
    $guid = [byte[]]$bytes[0..15]
    $guid[7] = ($guid[7] -band 15) -bor 128
    $guid[8] = ($guid[8] -band 63) -bor 128
    return [guid]::new($guid).ToString('D').ToUpperInvariant()
}

function Get-FileId([string]$RelativePath) {
    return 'F_' + ($RelativePath -creplace '[^A-Za-z0-9]', '_')
}

function Write-ComponentSource([string]$Path, [string]$Family, [string]$RegistryKey) {
    $xml = [xml]'<Wix xmlns="http://wixtoolset.org/schemas/v4/wxs"><Fragment><ComponentGroup Id="ReleasePayload"/></Fragment></Wix>'
    $group = $xml.DocumentElement.FirstChild.FirstChild
    foreach ($relative in ($payloadPaths + $manifestName + $catalogName)) {
        $id = Get-FileId $relative
        $component = $xml.CreateElement('Component', $group.NamespaceURI)
        $component.SetAttribute('Id', "C_$id")
        $component.SetAttribute('Directory', $(if ($relative.Contains('/')) { 'UpdaterFolder' } else { 'INSTALLFOLDER' }))
        $component.SetAttribute('Guid', (Get-PackageGuid $Family $relative))
        $component.SetAttribute('Bitness', 'always64')
        $file = $xml.CreateElement('File', $group.NamespaceURI)
        $file.SetAttribute('Id', $id)
        $file.SetAttribute('Source', '$(var.Payload)\' + $relative.Replace('/','\'))
        [void]$component.AppendChild($file)
        $registry = $xml.CreateElement('RegistryValue', $group.NamespaceURI)
        foreach ($pair in @{Root='HKCU';Key="$RegistryKey\Components";Name=$id;Value='1';Type='integer';KeyPath='yes'}.GetEnumerator()) {
            $registry.SetAttribute($pair.Key, $pair.Value)
        }
        [void]$component.AppendChild($registry)
        [void]$group.AppendChild($component)
    }
    $xml.Save($Path)
}

function New-WindowsMsi {
    param([string]$Version, [string]$Payload, [string]$Guard, [string]$OutputFile,
          [string]$Scratch, [string]$WixPath)
    $Name = 'RiverSwarm'
    $Family = $upgradeId
    $RegKey = 'Software\RiverSwarm\Installer'
    [void][IO.Directory]::CreateDirectory($Scratch)
    $msiVersion = Get-MsiVersion $Version
    $source = Join-Path $Scratch 'payload.wxs'
    Write-ComponentSource $source $Family $RegKey
    $params = @('build','-arch','x64','-o',$OutputFile,'-intermediateFolder',$Scratch,'-pdbtype','none')
    $defines = [ordered]@{ Name=$Name; MsiVersion=$msiVersion; Release=$Version; Family=$Family
        ProductCode=(Get-PackageGuid $Family "release/$Version"); RegistrationGuid=(Get-PackageGuid $Family 'registration')
        RegKey=$RegKey; Payload=$Payload; Guard=$Guard }
    foreach ($entry in $defines.GetEnumerator()) { $params += @('-d', ($entry.Key+'='+$entry.Value)) }
    $params += @((Join-Path $PSScriptRoot 'RiverSwarm.wxs'), $source)
    Invoke-Wix $WixPath $params
}
