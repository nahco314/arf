# Installs arf and cargo-arf.
#
#   irm https://github.com/nahco314/arf/releases/latest/download/install.ps1 | iex
#
# Environment variables:
#   ARF_VERSION        the version to install, such as 0.1.0 (default: the latest)
#   ARF_INSTALL_DIR    where to install (default: $CARGO_HOME\bin if it exists, or ~\.local\bin)
#   ARF_DOWNLOAD_BASE  where to download from, laid out like the releases page of GitHub

# A script block, so that nothing changes in the session that runs `iex`.
& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue' # Makes downloads much faster in Windows PowerShell

    $base = if ($env:ARF_DOWNLOAD_BASE) { $env:ARF_DOWNLOAD_BASE } else { 'https://github.com/nahco314/arf/releases' }
    $url = if ($env:ARF_VERSION -and $env:ARF_VERSION -ne 'latest') {
        "$base/download/v$($env:ARF_VERSION -replace '^v', '')"
    } else {
        "$base/latest/download"
    }

    # The second variable is set in a 32-bit PowerShell.
    $arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
    $target = switch ($arch) {
        'AMD64' { 'x86_64-pc-windows-msvc' }
        'ARM64' { 'aarch64-pc-windows-msvc' }
        default { throw "arf: there is no binary for '$arch'; build arf from source with cargo" }
    }
    $archive = "arf-$target.zip"

    $dir = $env:ARF_INSTALL_DIR
    if (-not $dir) {
        $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME '.cargo' }
        $dir = Join-Path $cargoHome 'bin'
        if (-not (Test-Path $dir)) { $dir = Join-Path (Join-Path $HOME '.local') 'bin' }
    }

    $tmp = Join-Path ([IO.Path]::GetTempPath()) "arf-$([Guid]::NewGuid())"
    New-Item -ItemType Directory $tmp | Out-Null
    try {
        # Windows PowerShell 5.1 may not use TLS 1.2 by itself.
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        foreach ($file in $archive, 'SHA256SUMS') {
            Invoke-WebRequest "$url/$file" -OutFile (Join-Path $tmp $file) -UseBasicParsing
        }
        $expected = Get-Content (Join-Path $tmp 'SHA256SUMS') |
            ForEach-Object { , ($_ -split '\s+') } |
            Where-Object { $_[1] -eq $archive } |
            ForEach-Object { $_[0] }
        if (-not $expected) { throw "arf: SHA256SUMS does not list $archive" }
        $actual = (Get-FileHash (Join-Path $tmp $archive) -Algorithm SHA256).Hash
        if ($actual -ne $expected) { throw "arf: the checksum of $archive does not match" }
        Expand-Archive (Join-Path $tmp $archive) $tmp

        New-Item -ItemType Directory -Force $dir | Out-Null
        foreach ($bin in 'arf.exe', 'cargo-arf.exe') {
            Copy-Item (Join-Path $tmp $bin) (Join-Path $dir $bin) -Force
        }
    } finally {
        Remove-Item -Recurse -Force $tmp
    }

    Write-Host "Installed $(& (Join-Path $dir 'arf.exe') --version) to $dir"
    if (($env:PATH -split [IO.Path]::PathSeparator) -notcontains $dir) {
        Write-Host "$dir is not on your PATH. Add it to use ``arf`` and ``cargo arf``."
    }
}
