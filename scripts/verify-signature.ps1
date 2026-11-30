<#
.SYNOPSIS
    Verifies the Authenticode signature of Relie binaries (installer / exe / dll / msi).

.DESCRIPTION
    For each file, runs `signtool verify /pa /v` when signtool.exe is available (PATH or the
    Windows 10/11 SDK under "Windows Kits\10\bin"). When signtool is not found, falls back to
    PowerShell's Get-AuthenticodeSignature and requires Status = Valid.

    Exit codes:
      0  every file is signed and the signature chain verifies
      1  at least one file is unsigned or its signature is invalid
      2  no files matched the given path(s)

.PARAMETER Path
    Files and/or directories to check. Directories are scanned (non-recursively) for
    *.exe, *.dll and *.msi. Defaults to target\release\bundle\nsis (the Tauri NSIS output).

.PARAMETER NoSigntool
    Skip signtool and use Get-AuthenticodeSignature only.

.EXAMPLE
    .\scripts\verify-signature.ps1

.EXAMPLE
    .\scripts\verify-signature.ps1 -Path .\target\release\bundle\nsis\Relie_0.3.56_x64-setup.exe
#>
[CmdletBinding()]
param(
    [Parameter(Position = 0, ValueFromPipeline = $true, ValueFromPipelineByPropertyName = $true)]
    [Alias('FullName')]
    [string[]]$Path,

    [switch]$NoSigntool
)

begin {
    $ErrorActionPreference = 'Stop'
    $RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
    $collected = [System.Collections.Generic.List[string]]::new()

    function Find-Signtool {
        $cmd = Get-Command signtool.exe -ErrorAction SilentlyContinue
        if ($cmd) { return $cmd.Source }

        $roots = @(${env:ProgramFiles(x86)}, $env:ProgramFiles) | Where-Object { $_ }
        foreach ($root in $roots) {
            $kits = Join-Path $root 'Windows Kits\10\bin'
            if (-not (Test-Path $kits)) { continue }
            $arch = if ([Environment]::Is64BitOperatingSystem) { 'x64' } else { 'x86' }
            $hit = Get-ChildItem -Path $kits -Directory -ErrorAction SilentlyContinue |
                Where-Object { $_.Name -match '^\d+\.\d+\.\d+\.\d+$' } |
                Sort-Object { [version]$_.Name } -Descending |
                ForEach-Object { Join-Path $_.FullName "$arch\signtool.exe" } |
                Where-Object { Test-Path $_ } |
                Select-Object -First 1
            if ($hit) { return $hit }
            $legacy = Join-Path $kits "$arch\signtool.exe"
            if (Test-Path $legacy) { return $legacy }
        }
        return $null
    }
}

process {
    foreach ($p in $Path) { if ($p) { $collected.Add($p) } }
}

end {
    if ($collected.Count -eq 0) {
        $collected.Add((Join-Path $RepoRoot 'target\release\bundle\nsis'))
    }

    $files = foreach ($p in $collected) {
        if (-not (Test-Path -LiteralPath $p)) {
            Write-Host "[WARN] Path not found: $p" -ForegroundColor Yellow
            continue
        }
        $item = Get-Item -LiteralPath $p
        if ($item.PSIsContainer) {
            Get-ChildItem -LiteralPath $item.FullName -File |
                Where-Object { $_.Extension -in '.exe', '.dll', '.msi' } |
                ForEach-Object { $_.FullName }
        }
        else {
            $item.FullName
        }
    }
    $files = @($files | Sort-Object -Unique)

    if ($files.Count -eq 0) {
        Write-Host "[ERROR] No .exe/.dll/.msi files found in: $($collected -join ', ')" -ForegroundColor Red
        exit 2
    }

    $signtool = if ($NoSigntool) { $null } else { Find-Signtool }
    if ($signtool) {
        Write-Host "[INFO] Using signtool: $signtool" -ForegroundColor DarkCyan
    }
    else {
        Write-Host "[INFO] signtool.exe not found; falling back to Get-AuthenticodeSignature" -ForegroundColor DarkCyan
    }

    $failed = 0
    foreach ($file in $files) {
        Write-Host "`n--- $file" -ForegroundColor Cyan
        $ok = $false

        if ($signtool) {
            $prev = $ErrorActionPreference
            $ErrorActionPreference = 'Continue'
            try {
                $out = & $signtool verify /pa /v "$file" 2>&1
                $code = $LASTEXITCODE
            }
            finally {
                $ErrorActionPreference = $prev
            }
            $out | ForEach-Object { Write-Host "    $_" }
            $ok = ($code -eq 0)
            if (-not $ok) { Write-Host "    signtool exit code: $code" -ForegroundColor Red }
        }
        else {
            $sig = Get-AuthenticodeSignature -LiteralPath $file
            Write-Host "    Status:    $($sig.Status)"
            Write-Host "    Message:   $($sig.StatusMessage)"
            if ($sig.SignerCertificate) {
                Write-Host "    Signer:    $($sig.SignerCertificate.Subject)"
                Write-Host "    Issuer:    $($sig.SignerCertificate.Issuer)"
                Write-Host "    Expires:   $($sig.SignerCertificate.NotAfter)"
            }
            if ($sig.TimeStamperCertificate) {
                Write-Host "    Timestamp: $($sig.TimeStamperCertificate.Subject)"
            }
            else {
                Write-Host "    Timestamp: (none; signature becomes invalid when the certificate expires)" -ForegroundColor Yellow
            }
            $ok = ($sig.Status -eq [System.Management.Automation.SignatureStatus]::Valid)
        }

        if ($ok) {
            Write-Host "[OK] Signed and valid: $file" -ForegroundColor Green
        }
        else {
            Write-Host "[FAIL] Unsigned or invalid signature: $file" -ForegroundColor Red
            $failed++
        }
    }

    Write-Host ""
    if ($failed -gt 0) {
        Write-Host "[ERROR] $failed of $($files.Count) file(s) failed signature verification." -ForegroundColor Red
        exit 1
    }
    Write-Host "[OK] All $($files.Count) file(s) have valid signatures." -ForegroundColor Green
    exit 0
}
