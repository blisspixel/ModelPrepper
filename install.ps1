# Install an official native release, or an explicitly verified offline archive.
[CmdletBinding()]
param(
    [string]$Version = 'latest',
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA 'ModelPrepper\bin'),
    [string]$ArchivePath,
    [string]$Sha256,
    [string]$Sha512,
    [switch]$NoPath,
    [string]$VerifyOnlineSource
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$verifySource = $PSBoundParameters.ContainsKey('VerifyOnlineSource')
if ($verifySource) {
    if ($VerifyOnlineSource -cnotmatch '\A[0-9a-f]{40}\z') { throw 'Expected a full source commit.' }
    if ($Version -eq 'latest') { throw 'Online verification requires an explicit version.' }
    $ghPath = (Get-Command gh -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
}
if ($env:OS -ne 'Windows_NT') { throw 'Use install.sh on Linux or macOS.' }
$architecture = $env:PROCESSOR_ARCHITECTURE
if ($env:PROCESSOR_ARCHITEW6432) { $architecture = $env:PROCESSOR_ARCHITEW6432 }
if ($architecture -ne 'AMD64') { throw 'This installer supports native Windows x64. Other architectures are not qualified.' }
if ([string]::IsNullOrWhiteSpace($InstallDir)) { throw 'InstallDir cannot be empty.' }
if ($InstallDir.Contains(';')) { throw 'InstallDir cannot contain semicolons.' }
if (@($InstallDir.ToCharArray() | Where-Object { [char]::IsControl($_) }).Count -gt 0) { throw 'InstallDir cannot contain control characters.' }
if ($InstallDir -match '(?:^|[\\/])\.\.(?:[\\/]|$)') { throw 'InstallDir cannot contain parent directory segments.' }
$InstallDir = [IO.Path]::GetFullPath($InstallDir)
$work = Join-Path ([IO.Path]::GetTempPath()) ('modelprepper-install-' + [guid]::NewGuid())
$candidate = $null
$licenseCandidate = $null
$backup = $null
$licenseBackup = $null
$published = $false
New-Item -ItemType Directory -Path $work | Out-Null
$originalTls = [Net.ServicePointManager]::SecurityProtocol
function Invoke-SafeDownload {
    param(
        [string]$Uri,
        [string]$OutFile,
        [int64]$MaxBytes,
        [string]$Accept
    )
    Add-Type -AssemblyName System.Net.Http
    $allowedHosts = @('api.github.com', 'github.com', 'objects.githubusercontent.com', 'release-assets.githubusercontent.com')
    $handler = New-Object System.Net.Http.HttpClientHandler
    $handler.AllowAutoRedirect = $false
    $handler.UseCookies = $false
    $client = New-Object System.Net.Http.HttpClient($handler)
    $client.Timeout = [TimeSpan]::FromSeconds(120)
    try {
        $current = [Uri]$Uri
        for ($hop = 0; $hop -le 5; $hop++) {
            if ($current.Scheme -cne 'https' -or !$current.IsDefaultPort -or ![string]::IsNullOrEmpty($current.UserInfo) -or ($allowedHosts -notcontains $current.Host)) {
                throw 'Release URL or redirect is outside the allowed GitHub HTTPS origins.'
            }
            $request = New-Object System.Net.Http.HttpRequestMessage([System.Net.Http.HttpMethod]::Get, $current)
            $request.Headers.Add('User-Agent', 'modelprepper-installer')
            if ($Accept) { $request.Headers.Add('Accept', $Accept) }
            $response = $client.SendAsync($request, [System.Net.Http.HttpCompletionOption]::ResponseHeadersRead).GetAwaiter().GetResult()
            try {
                $status = [int]$response.StatusCode
                if ($status -in @(301, 302, 303, 307, 308)) {
                    if ($hop -eq 5) { throw 'Release endpoint exceeded redirect limit.' }
                    $loc = $response.Headers.Location
                    if (!$loc) { throw 'Redirect has no valid Location header.' }
                    $current = if ($loc.IsAbsoluteUri) { $loc } else { New-Object Uri($current, $loc) }
                    continue
                }
                if ($status -ne 200) { throw "Release endpoint returned HTTP $status." }
                $inStream = $response.Content.ReadAsStreamAsync().GetAwaiter().GetResult()
                $outStream = [IO.File]::Open($OutFile, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
                $buffer = New-Object byte[] 65536
                $written = [int64]0
                try {
                    while (($read = $inStream.Read($buffer, 0, $buffer.Length)) -gt 0) {
                        $written += $read
                        if ($written -gt $MaxBytes) { throw 'Release download exceeds the safety byte limit.' }
                        $outStream.Write($buffer, 0, $read)
                    }
                    $outStream.Flush($true)
                } finally {
                    $outStream.Dispose()
                    $inStream.Dispose()
                }
                return
            } finally {
                $response.Dispose()
                $request.Dispose()
            }
        }
    } finally {
        $client.Dispose()
        $handler.Dispose()
    }
}
try {
    $tlsProtocols = [Net.SecurityProtocolType]::Tls12
    if ([Enum]::GetNames([Net.SecurityProtocolType]) -contains 'Tls13') {
        $tlsProtocols = $tlsProtocols -bor [Net.SecurityProtocolType]::Tls13
    }
    [Net.ServicePointManager]::SecurityProtocol = $tlsProtocols
    if ($ArchivePath) {
        if ($Version -eq 'latest' -or !$Sha256) { throw 'Offline installation requires -Version and -Sha256 from trusted release checksums.' }
    } else {
        if ($Sha256) { throw '-Sha256 is only supported with -ArchivePath.' }
        if ($Sha512) { throw '-Sha512 is only supported with -ArchivePath.' }
        if ($Version -eq 'latest') {
            try {
                $releaseFile = Join-Path $work 'release.json'
                Invoke-SafeDownload -Uri 'https://api.github.com/repos/blisspixel/ModelPrepper/releases/latest' -OutFile $releaseFile -MaxBytes 1048576 -Accept 'application/vnd.github+json'
                $release = Get-Content -LiteralPath $releaseFile -Raw | ConvertFrom-Json
                if ($release.draft -or $release.prerelease -or !$release.tag_name -or $release.tag_name.Contains('-') -or $release.tag_name -ceq 'v0.1.0') {
                    throw 'Latest release is a prerelease or preview.'
                }
                $Version = $release.tag_name
            } catch { throw 'No stable release could be resolved. Build from source or specify a published version.' }
        }
    }
    if ($Version -cnotmatch '^v(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)(?:-(?:0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*)(?:\.(?:0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*))*)?$') { throw 'Version must be a release tag such as v0.2.0.' }
    if ($Version -match '\s') { throw 'Invalid version.' }
    $asset = "modelprepper-$Version-x86_64-pc-windows-msvc.zip"
    $stagedArchive = Join-Path $work $asset
    if (!$ArchivePath) {
        $base = "https://github.com/blisspixel/ModelPrepper/releases/download/$Version"
        $manifest = Join-Path $work 'SHA256SUMS'
        Invoke-SafeDownload -Uri "$base/SHA256SUMS" -OutFile $manifest -MaxBytes 262144 -Accept ''
        $matchesFound = @(Get-Content -LiteralPath $manifest | Where-Object {
            $fields = @($_ -split '\s+')
            $fields.Count -eq 2 -and $fields[1] -ceq $asset
        })
        if ($matchesFound.Count -ne 1 -or $matchesFound[0] -cnotmatch ('^[0-9a-f]{64}  ' + [regex]::Escape($asset) + '$')) { throw 'Release checksum entry is missing, invalid, or duplicated.' }
        $Sha256 = $matchesFound[0].Substring(0, 64)
        Invoke-SafeDownload -Uri "$base/$asset" -OutFile $stagedArchive -MaxBytes 134217728 -Accept ''
        $manifest512 = Join-Path $work 'SHA512SUMS'
        $hasManifest512 = $false
        try {
            Invoke-SafeDownload -Uri "$base/SHA512SUMS" -OutFile $manifest512 -MaxBytes 262144 -Accept ''
            $hasManifest512 = $true
        } catch {}
        if ($hasManifest512) {
            $matches512 = @(Get-Content -LiteralPath $manifest512 | Where-Object {
                $fields = @($_ -split '\s+')
                $fields.Count -eq 2 -and $fields[1] -ceq $asset
            })
            if ($matches512.Count -ne 1 -or $matches512[0] -cnotmatch ('^[0-9a-f]{128}  ' + [regex]::Escape($asset) + '$')) { throw 'Release SHA-512 checksum entry is missing, invalid, or duplicated.' }
            $Sha512 = $matches512[0].Substring(0, 128)
        }
    } else {
        $resolvedArchive = [IO.Path]::GetFullPath($ArchivePath)
        if (![IO.File]::Exists($resolvedArchive)) { throw 'Archive does not exist.' }
        $archiveItem = Get-Item -Force -LiteralPath $resolvedArchive
        if ($archiveItem.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Archive cannot be a symlink or reparse point.' }
        if ($archiveItem.Length -gt 134217728) { throw 'Archive exceeds the 128 MiB installer limit.' }
        Copy-Item -LiteralPath $resolvedArchive -Destination $stagedArchive
    }
    if ($Sha256 -cnotmatch '^[0-9a-f]{64}$') { throw 'Sha256 must be 64 lowercase hexadecimal characters.' }
    $hashStream = [IO.File]::OpenRead($stagedArchive)
    $hasher = [Security.Cryptography.SHA256]::Create()
    try { $actualHash = [BitConverter]::ToString($hasher.ComputeHash($hashStream)).Replace('-', '').ToLowerInvariant() }
    finally { $hashStream.Dispose(); $hasher.Dispose() }
    if ($actualHash -cne $Sha256) { throw 'Archive checksum mismatch. Existing installation was retained.' }
    if ($Sha512) {
        if ($Sha512 -cnotmatch '^[0-9a-f]{128}$') { throw 'Sha512 must be 128 lowercase hexadecimal characters.' }
        $hashStream512 = [IO.File]::OpenRead($stagedArchive)
        $hasher512 = [Security.Cryptography.SHA512]::Create()
        try { $actualHash512 = [BitConverter]::ToString($hasher512.ComputeHash($hashStream512)).Replace('-', '').ToLowerInvariant() }
        finally { $hashStream512.Dispose(); $hasher512.Dispose() }
        if ($actualHash512 -cne $Sha512) { throw 'Archive SHA-512 checksum mismatch. Existing installation was retained.' }
    }
    if ($verifySource) {
        & $ghPath attestation verify $stagedArchive --hostname github.com `
            --repo blisspixel/ModelPrepper --deny-self-hosted-runners `
            --signer-workflow blisspixel/ModelPrepper/.github/workflows/release.yml `
            --source-ref "refs/tags/$Version" --source-digest $VerifyOnlineSource
        if ($LASTEXITCODE -ne 0) { throw 'Release provenance verification failed.' }
    }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $limit = [int64]134217728
    $zip = [IO.Compression.ZipFile]::OpenRead($stagedArchive)
    try {
        $executable = Join-Path $work 'modelprepper.exe'
        $names = @($zip.Entries | ForEach-Object { $_.FullName } | Sort-Object)
        if ($zip.Entries.Count -ne 2 -or ($names -join ',') -cne 'LICENSE,modelprepper.exe') { throw 'Archive must contain exactly modelprepper.exe and LICENSE.' }
        $buffer = New-Object byte[] 65536
        foreach ($entry in $zip.Entries) {
            $kind = ($entry.ExternalAttributes -shr 16) -band 0xF000
            if ($kind -ne 0 -and $kind -ne 0x8000) { throw 'Archive entries must be regular files.' }
            if ($entry.Length -gt $limit) { throw 'Archive entry exceeds the 128 MiB installer limit.' }
            $dest = Join-Path $work $entry.FullName
            $inStream = $entry.Open()
            $outStream = [IO.File]::Open($dest, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
            $written = [int64]0
            try {
                while (($read = $inStream.Read($buffer, 0, $buffer.Length)) -gt 0) {
                    $written += $read
                    if ($written -gt $limit) { throw 'Archive entry exceeds the 128 MiB installer limit.' }
                    $outStream.Write($buffer, 0, $read)
                }
                $outStream.Flush($true)
            } finally {
                $outStream.Dispose()
                $inStream.Dispose()
            }
        }
    } finally { $zip.Dispose() }
    $actualVersion = & $executable --version
    if ($LASTEXITCODE -ne 0) { throw 'Binary version check failed to run successfully. Check platform and runtime compatibility.' }
    if (!($actualVersion -is [string]) -or $actualVersion -cne "modelprepper $($Version.Substring(1))") { throw 'Binary version does not match release tag.' }
    $walk = $InstallDir
    while ($walk) {
        $walkItem = Get-Item -Force -LiteralPath $walk -ErrorAction SilentlyContinue
        if ($walkItem -and ($walkItem.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Install directory cannot have symlink or reparse-point ancestors.' }
        $parent = [IO.Directory]::GetParent($walk)
        if (!$parent) { break }
        $walk = $parent.FullName
    }
    $destination = Join-Path $InstallDir 'modelprepper.exe'
    $destItem = Get-Item -Force -LiteralPath $destination -ErrorAction SilentlyContinue
    if ($destItem -and (($destItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $destItem.PSIsContainer)) { throw 'Existing executable cannot be a symlink, reparse point, or directory.' }
    New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
    $licenseDestination = Join-Path $InstallDir 'modelprepper.LICENSE'
    $licenseItem = Get-Item -Force -LiteralPath $licenseDestination -ErrorAction SilentlyContinue
    if ($licenseItem -and (($licenseItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $licenseItem.PSIsContainer)) { throw 'Existing license cannot be a symlink, reparse point, or directory.' }
    $licenseCandidate = Join-Path $InstallDir ('.modelprepper-license-' + [guid]::NewGuid())
    Copy-Item -LiteralPath (Join-Path $work 'LICENSE') -Destination $licenseCandidate
    $candidate = Join-Path $InstallDir ('.modelprepper-' + [guid]::NewGuid() + '.exe')
    Copy-Item -LiteralPath $executable -Destination $candidate
    # Publish the executable last. If it is locked, restore the prior license
    # and keep any backup that could not be restored for manual recovery.
    if (Test-Path -LiteralPath $licenseDestination) {
        $licenseBackup = Join-Path $InstallDir ('.modelprepper-license-backup-' + [guid]::NewGuid())
        [IO.File]::Replace($licenseCandidate, $licenseDestination, $licenseBackup)
    }
    else { [IO.File]::Move($licenseCandidate, $licenseDestination) }
    $licenseCandidate = $null
    try {
        if (Test-Path -LiteralPath $destination) {
            $backup = Join-Path $InstallDir ('.modelprepper-backup-' + [guid]::NewGuid() + '.exe')
            [IO.File]::Replace($candidate, $destination, $backup)
        }
        else { [IO.File]::Move($candidate, $destination) }
        $candidate = $null
        $published = $true
    } catch {
        $reason = $_.Exception.Message
        try {
            if ($licenseBackup) {
                [IO.File]::Replace($licenseBackup, $licenseDestination, [NullString]::Value)
            }
            else { [IO.File]::Delete($licenseDestination) }
        } finally {
            # A license error must not block recovery of a missing executable.
            if ($backup -and [IO.File]::Exists($backup) -and ![IO.File]::Exists($destination)) {
                [IO.File]::Move($backup, $destination)
            }
        }
        throw "Executable replacement failed. Previous license state restored. $reason"
    }
    if (!$NoPath) {
        $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
        $parts = @($userPath -split ';' | Where-Object { $_ })
        if ($parts -notcontains $InstallDir) {
            [Environment]::SetEnvironmentVariable('Path', (($parts + $InstallDir) -join ';'), 'User')
        }
        if (@($env:Path -split ';') -notcontains $InstallDir) { $env:Path += ';' + $InstallDir }
    }
    Write-Output "Installed ModelPrepper $($Version.Substring(1)) at $destination"
    if ($Version -match '^v0\.[0-4]\.') {
        Write-Output 'Next: modelprepper config init --output config.local.toml --catalog catalog --volume models'
    } else {
        Write-Output 'New vault? Run modelprepper setup to preview local storage.'
    }
    if (!$NoPath) { Write-Output 'Open a new terminal to use the updated user PATH.' }
} finally {
    [Net.ServicePointManager]::SecurityProtocol = $originalTls
    if ($candidate -and (Test-Path -LiteralPath $candidate)) { Remove-Item -LiteralPath $candidate }
    if ($licenseCandidate -and (Test-Path -LiteralPath $licenseCandidate)) { Remove-Item -LiteralPath $licenseCandidate }
    if ($published -and $backup -and (Test-Path -LiteralPath $backup)) { Remove-Item -LiteralPath $backup }
    if ($published -and $licenseBackup -and (Test-Path -LiteralPath $licenseBackup)) { Remove-Item -LiteralPath $licenseBackup }
    if (Test-Path -LiteralPath $work) {
        $resolvedWork = [IO.Path]::GetFullPath($work)
        $tempRoot = [IO.Path]::GetFullPath([IO.Path]::GetTempPath()).TrimEnd('\') + '\'
        if (!$resolvedWork.StartsWith($tempRoot, [StringComparison]::OrdinalIgnoreCase) -or
            [IO.Path]::GetFileName($resolvedWork) -notmatch '^modelprepper-install-[0-9a-f-]{36}$' -or
            ((Get-Item -Force -LiteralPath $resolvedWork).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Refusing to clean an unexpected temporary directory.'
        }
        Remove-Item -LiteralPath $resolvedWork -Recurse -Force
    }
}
