# OPS-017. Inspect resource 1, never start the supplied executables.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Agent,
    [Parameter(Mandatory)][string]$Relay
)
$ErrorActionPreference = 'Stop'
$root = Join-Path (Split-Path -Parent $PSScriptRoot) 'target'
$null = New-Item -ItemType Directory -Force -Path $root
$kits = Join-Path $env:SystemDrive 'Program Files (x86)\Windows Kits\10\bin'
$mt = Get-ChildItem -Path (Join-Path $kits '*\x64\mt.exe') -File |
    Sort-Object { [version]$_.Directory.Parent.Name } | Select-Object -Last 1
if (!$mt) { throw 'Windows SDK manifest tool is missing' }

function Test-ApplicationManifest([string]$Binary, [string]$Name) {
    $file = Get-Item -LiteralPath $Binary
    if ($file.Name -cne $Name -or $file.Name -match 'update|setup|install') {
        throw "Unexpected executable name. Expected $Name"
    }
    $resource = Join-Path $root ("manifest-" + [guid]::NewGuid().ToString('N') + '.xml')
    try {
        & $mt.FullName '-nologo' "-inputresource:$($file.FullName);#1" "-out:$resource"
        if ($LASTEXITCODE -ne 0) { throw "Cannot extract embedded manifest for $Name" }
        & $mt.FullName '-nologo' '-manifest' $resource '-validate_manifest'
        if ($LASTEXITCODE -ne 0) { throw "Invalid manifest for $Name" }
        [xml]$xml = Get-Content -Encoding UTF8 -LiteralPath $resource -Raw
        $requested = $xml.GetElementsByTagName('requestedExecutionLevel', 'urn:schemas-microsoft-com:asm.v3')
        if ($requested.Count -ne 1 -or $requested[0].level -cne 'asInvoker' -or
                $requested[0].uiAccess -cne 'false') {
            throw "Unexpected requestedExecutionLevel for $Name"
        }
        Write-Output "$Name asInvoker uiAccess=false"
    } finally {
        if (Test-Path -LiteralPath $resource) { Remove-Item -LiteralPath $resource }
    }
}

Test-ApplicationManifest $Agent 'bfg.exe'
Test-ApplicationManifest $Relay 'zero-agent-relay.exe'
