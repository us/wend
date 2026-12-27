# Installs wend on Windows for the current user. Needs no administrator.
#
#   irm https://wend.usxperiments.com/install.ps1 | iex
#
# Options, as environment variables:
#   WEND_VERSION       a version other than the newest, for example 0.4.0
#   WEND_INSTALL_DIR   another folder; you put it on your PATH yourself

& {
    $ErrorActionPreference = 'Stop'
    # Windows PowerShell 5.1 draws a progress bar that slows downloads down a lot.
    $ProgressPreference = 'SilentlyContinue'
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $repo = 'https://github.com/us/wend'
    $asset = 'wend-x86_64-pc-windows-msvc.zip'
    $base = "$repo/releases/latest/download"
    if ($env:WEND_VERSION) { $base = "$repo/releases/download/v$($env:WEND_VERSION.TrimStart('v'))" }

    $dir = Join-Path $env:LOCALAPPDATA 'Programs\wend'
    if ($env:WEND_INSTALL_DIR) { $dir = $env:WEND_INSTALL_DIR }

    $tmp = Join-Path ([IO.Path]::GetTempPath()) "wend-$([Guid]::NewGuid())"
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        Write-Host 'Downloading wend'
        $zip = Join-Path $tmp $asset
        if ($env:WEND_DOWNLOAD_BASE) {
            # The release tests point this at a folder of archives.
            Copy-Item (Join-Path $env:WEND_DOWNLOAD_BASE $asset) $zip
            Copy-Item (Join-Path $env:WEND_DOWNLOAD_BASE "$asset.sha256") "$zip.sha256"
        } else {
            Invoke-WebRequest -UseBasicParsing "$base/$asset" -OutFile $zip
            Invoke-WebRequest -UseBasicParsing "$base/$asset.sha256" -OutFile "$zip.sha256"
        }

        $want = ((Get-Content "$zip.sha256" -Raw).Trim() -split '\s+')[0]
        $got = (Get-FileHash $zip -Algorithm SHA256).Hash
        if ($want -ne $got) { throw 'the download does not match its checksum; nothing was installed' }

        Expand-Archive $zip -DestinationPath $tmp -Force
        $new = Join-Path $tmp 'wend.exe'
        $version = & $new --version
        if (-not $version) { throw 'the downloaded wend does not run on this machine; nothing was installed' }

        New-Item -ItemType Directory -Path $dir -Force | Out-Null
        $exe = Join-Path $dir 'wend.exe'
        # A running wend.exe cannot be overwritten, but it can be renamed. One
        # that still runs keeps its name until a later install.
        Remove-Item "$exe.*.old" -Force -ErrorAction SilentlyContinue
        $old = "$exe.$([Guid]::NewGuid()).old"
        $had = Test-Path $exe
        if ($had) { Move-Item $exe $old }
        try { Move-Item $new $exe } catch {
            if ($had) { Move-Item $old $exe }
            throw
        }
        Remove-Item "$exe.*.old" -Force -ErrorAction SilentlyContinue

        Write-Host "Installed $version in $dir"
    } finally {
        Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
    }

    # `wend setup` asks about the agents, wend cloud and other machines. Only
    # with a person at the terminal: a script never changes any of it.
    if (-not ([Console]::IsInputRedirected -or [Console]::IsOutputRedirected)) {
        # A wend before 0.6.0 has no setup; its complaint ends up in the catch.
        try {
            & $exe setup --help *> $null
            if ($LASTEXITCODE -eq 0) {
                Write-Host ''
                & $exe setup
            }
        } catch { }
    }

    if (($env:Path -split ';') -notcontains $dir) {
        if ($env:WEND_INSTALL_DIR) {
            Write-Host "$dir is not on your PATH. Add it to run wend by its name."
            return
        }
        # Read and written unexpanded: %USERPROFILE% entries stay as they are.
        $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
        $path = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
        if (($path -split ';') -notcontains $dir) {
            $key.SetValue('Path', (@($path.TrimEnd(';'), $dir) -ne '' -join ';'), 'ExpandString')
            # Tells open programs that the environment changed.
            [Environment]::SetEnvironmentVariable('WEND_PATH_CHANGED', [NullString]::Value, 'User')
        }
        $key.Close()
        $env:Path = "$env:Path;$dir"
    }
    Write-Host ''
    Write-Host 'Next: wend'
}
