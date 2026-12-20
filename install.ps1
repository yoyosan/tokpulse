# TokPulse Windows Installer
# Usage: irm https://raw.githubusercontent.com/yoyosan/tokpulse/main/install.ps1 | iex
# Optional environment overrides:
#   $env:TOKPULSE_VERSION     = "v0.1.4"   # defaults to "latest"
#   $env:TOKPULSE_INSTALL_DIR = "C:\path"  # defaults to "$env:LOCALAPPDATA\tokpulse\bin"

& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'

    # Ensure TLS 1.2+ on Windows PowerShell 5.1
    try {
        [Net.ServicePointManager]::SecurityProtocol = `
            [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    } catch {
        # Ignore on runtimes where ServicePointManager is managed automatically
    }

    $Repo = 'yoyosan/tokpulse'
    $InstallDir = if ($env:TOKPULSE_INSTALL_DIR) {
        $env:TOKPULSE_INSTALL_DIR
    } else {
        Join-Path $env:LOCALAPPDATA 'tokpulse\bin'
    }
    $Version = if ($env:TOKPULSE_VERSION) { $env:TOKPULSE_VERSION } else { 'latest' }

    $Arch = $env:PROCESSOR_ARCHITECTURE
    if ($env:PROCESSOR_ARCHITEW6432) {
        $Arch = $env:PROCESSOR_ARCHITEW6432
    }
    switch ($Arch) {
        'AMD64' { $Target = 'x86_64-pc-windows-msvc' }
        'ARM64' { $Target = 'x86_64-pc-windows-msvc' }
        default {
            throw "Unsupported Windows architecture: $Arch (build from source with cargo)"
        }
    }

    $Headers = @{ 'User-Agent' = 'tokpulse-installer' }
    $IwrCommon = @{ Headers = $Headers }
    if ($PSVersionTable.PSVersion.Major -lt 6) {
        $IwrCommon['UseBasicParsing'] = $true
    }

    if ($Version -eq 'latest') {
        $Release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/latest" @IwrCommon
        $Tag = $Release.tag_name
        if (-not $Tag) {
            throw 'Could not determine latest release tag from GitHub.'
        }
    } else {
        $Tag = if ($Version.StartsWith('v')) { $Version } else { "v$Version" }
    }

    $Archive = "tokpulse-$Tag-$Target.zip"
    $BaseUrl = "https://github.com/$Repo/releases/download/$Tag"
    $TmpDir = Join-Path ([IO.Path]::GetTempPath()) ("tokpulse-install-" + [Guid]::NewGuid().ToString('N'))

    New-Item -ItemType Directory -Force -Path $TmpDir | Out-Null
    try {
        $ZipPath = Join-Path $TmpDir $Archive
        $SumsPath = Join-Path $TmpDir 'SHA256SUMS.txt'
        $ExtractDir = Join-Path $TmpDir 'extract'

        Write-Host "Downloading TokPulse $Tag ($Target)..."
        Invoke-WebRequest -Uri "$BaseUrl/$Archive" -OutFile $ZipPath @IwrCommon
        Invoke-WebRequest -Uri "$BaseUrl/SHA256SUMS.txt" -OutFile $SumsPath @IwrCommon

        Write-Host 'Verifying SHA-256 checksum...'
        $Expected = $null
        $Pattern = '^([0-9a-fA-F]{64})\s+\*?' + [regex]::Escape($Archive) + '$'
        foreach ($Line in (Get-Content -Path $SumsPath)) {
            if ($Line.Trim() -match $Pattern) {
                $Expected = $Matches[1].ToLowerInvariant()
                break
            }
        }
        if (-not $Expected) {
            throw "Checksum entry for $Archive not found in SHA256SUMS.txt"
        }

        $Actual = (Get-FileHash -Path $ZipPath -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($Expected -ne $Actual) {
            throw "Checksum mismatch! Expected $Expected, got $Actual"
        }

        Expand-Archive -Path $ZipPath -DestinationPath $ExtractDir -Force
        $ExeSrc = Join-Path $ExtractDir 'tokpulse.exe'
        if (-not (Test-Path -Path $ExeSrc -PathType Leaf)) {
            throw "Expected tokpulse.exe inside $Archive"
        }

        New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
        $ExeDst = Join-Path $InstallDir 'tokpulse.exe'

        # If TokPulse is currently running from $ExeDst, stop it cleanly before upgrading and restart after
        $WasRunning = $false
        $RunningProcs = @(Get-Process -Name 'tokpulse' -ErrorAction SilentlyContinue | Where-Object {
            $_.Path -and ($_.Path -ieq $ExeDst)
        })
        if ($RunningProcs.Count -gt 0) {
            $WasRunning = $true
            Write-Host 'Stopping running TokPulse instance for upgrade...'
            $RunningProcs | Stop-Process -Force -ErrorAction SilentlyContinue
            Start-Sleep -Milliseconds 400
        }

        try {
            Copy-Item -Path $ExeSrc -Destination $ExeDst -Force
        } catch {
            throw "Could not overwrite $ExeDst (is TokPulse tray currently running? Quit TokPulse and re-run). Details: $($_.Exception.Message)"
        }

        if ($WasRunning) {
            Write-Host 'Restarting TokPulse tray in the background...'
            Start-Process -FilePath 'conhost.exe' -ArgumentList '--headless', "`"$ExeDst`"", 'tray' | Out-Null
        }

        # Add $InstallDir to User PATH if not already present (no admin/UAC required)
        $NormInstall = $InstallDir.TrimEnd('\')
        $UserPath = [Environment]::GetEnvironmentVariable('Path', 'User')
        $UserEntries = @()
        if ($UserPath) {
            $UserEntries = $UserPath -split ';' | Where-Object { $_ -and $_.Trim() -ne '' }
        }
        $AlreadyInUserPath = $false
        foreach ($Entry in $UserEntries) {
            if ($Entry.Trim().TrimEnd('\') -ieq $NormInstall) {
                $AlreadyInUserPath = $true
                break
            }
        }
        if (-not $AlreadyInUserPath) {
            $NewUserPath = if ($UserEntries.Count -gt 0) {
                ($UserEntries -join ';') + ';' + $InstallDir
            } else {
                $InstallDir
            }
            [Environment]::SetEnvironmentVariable('Path', $NewUserPath, 'User')
            Write-Host "Added $InstallDir to your user PATH."
        }

        # Also update the current PowerShell session's PATH so `tokpulse` works immediately
        $ProcEntries = @()
        if ($env:Path) {
            $ProcEntries = $env:Path -split ';' | Where-Object { $_ -and $_.Trim() -ne '' }
        }
        $AlreadyInProcPath = $false
        foreach ($Entry in $ProcEntries) {
            if ($Entry.Trim().TrimEnd('\') -ieq $NormInstall) {
                $AlreadyInProcPath = $true
                break
            }
        }
        if (-not $AlreadyInProcPath) {
            $env:Path = "$InstallDir;$env:Path"
        }

        Write-Host "Installed tokpulse $Tag to $ExeDst"
        Write-Host 'Next steps:'
        Write-Host '  tokpulse autostart install  # start system tray app now & at login'
        Write-Host '  tokpulse doctor             # detect local coding agents'
        Write-Host '  tokpulse report --open      # open offline ECharts 6 dashboards'
        Write-Host '  tokpulse tray               # or run tray app in the foreground'
    } finally {
        if (Test-Path -Path $TmpDir) {
            Remove-Item -Path $TmpDir -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
}
