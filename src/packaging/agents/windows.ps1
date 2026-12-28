# Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
# licensed under the terms of the MIT license which can be found in the
# root directory of this project.

# Installs the Outpost agents on Windows. The server fills in what is between
# @ signs and serves this as /install/windows.ps1. It works with the Windows
# PowerShell 5.1 every Windows has.

function Install-Outpost {
    $ErrorActionPreference = 'Stop'
    # Drawing its progress makes a download many times slower.
    $ProgressPreference = 'SilentlyContinue'
    $url = '@URL@'
    $token = '@TOKEN@'
    $sha256 = '@SHA256_WINDOWS@'

    $architecture = $env:PROCESSOR_ARCHITEW6432
    if (-not $architecture) { $architecture = $env:PROCESSOR_ARCHITECTURE }
    if ($architecture -ne 'AMD64') {
        throw "Outpost: there are agents for x86_64 only, not for $architecture."
    }
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal $identity
    if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        throw 'Outpost: this needs administrator rights. Run it in a PowerShell opened as administrator.'
    }

    [Net.ServicePointManager]::SecurityProtocol =
        [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    # Not the user's own directory: programs without administrator rights
    # could exchange the file there after it was checked.
    $directory = Join-Path $env:SystemRoot "Temp\outpost-$([Guid]::NewGuid())"
    New-Item -ItemType Directory -Path $directory | Out-Null
    try {
        $setup = Join-Path $directory 'outpost-setup.exe'
        Invoke-WebRequest -UseBasicParsing -OutFile $setup `
            -Uri "$url/download/outpost-setup/windows?token=$token"
        if ((Get-FileHash -Algorithm SHA256 -LiteralPath $setup).Hash -ne $sha256) {
            throw 'Outpost: the downloaded installer is damaged.'
        }
        & $setup install --silent --url $url --token $token
        if ($LASTEXITCODE -ne 0) {
            throw 'Outpost: the installation failed.'
        }
        Write-Host 'This device is connected to Outpost.'
    }
    finally {
        Remove-Item -Recurse -Force -LiteralPath $directory -ErrorAction SilentlyContinue
    }
}

Install-Outpost
