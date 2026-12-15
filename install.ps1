# Installs the isles command-line tool on Windows.
#   ISLES_VERSION      release to install, such as 0.1.0 (default: latest)
#   ISLES_INSTALL_DIR  where to put the binary (default: %LOCALAPPDATA%\isles\bin)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
# Windows PowerShell 5.1 may not offer TLS 1.2 by default.
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

$repo = 'https://github.com/islessh/cli'

# PROCESSOR_ARCHITEW6432 holds the machine's architecture in a 32-bit shell.
$machine = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
# There is no ARM64 build; Windows on ARM runs the x86_64 one under emulation.
if ($machine -notin 'AMD64', 'ARM64') {
    throw "isles install: unsupported architecture: $machine"
}
$asset = 'isles-windows-x86_64.exe'

$base = if ($env:ISLES_VERSION) {
    "$repo/releases/download/v$($env:ISLES_VERSION.TrimStart('v'))"
} else {
    "$repo/releases/latest/download"
}
$dir = if ($env:ISLES_INSTALL_DIR) { $env:ISLES_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'isles\bin' }

$tmp = Join-Path ([IO.Path]::GetTempPath()) "isles-install-$([Guid]::NewGuid().ToString('N'))"
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    $binary = Join-Path $tmp 'isles.exe'
    $sums = Join-Path $tmp 'SHA256SUMS'
    Invoke-WebRequest -UseBasicParsing -Uri "$base/$asset" -OutFile $binary
    Invoke-WebRequest -UseBasicParsing -Uri "$base/SHA256SUMS" -OutFile $sums

    $expected = $null
    foreach ($line in Get-Content $sums) {
        $hash, $name = $line.Trim() -split '\s+', 2
        if ($name -and $name.TrimStart('*') -eq $asset) { $expected = $hash }
    }
    if (-not $expected) {
        throw "isles install: SHA256SUMS has no entry for $asset"
    }
    $actual = (Get-FileHash -Algorithm SHA256 -Path $binary).Hash
    if ($actual -ne $expected) {
        throw "isles install: checksum mismatch for ${asset}: expected $expected, got $actual"
    }

    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    # Windows will not replace a file in place, and not at all while it runs: move the old one aside first.
    $target = Join-Path $dir 'isles.exe'
    $old = "$target.old"
    Remove-Item -Force -Path $old -ErrorAction SilentlyContinue
    if (Test-Path $target) { Move-Item -Force -Path $target -Destination $old }
    Move-Item -Path $binary -Destination $target
    Remove-Item -Force -Path $old -ErrorAction SilentlyContinue
} finally {
    Remove-Item -Recurse -Force -Path $tmp -ErrorAction SilentlyContinue
}

# Read and write the registry value unexpanded, so entries such as
# %USERPROFILE%\bin are kept as they are.
$key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
$userPath = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
$entries = $userPath -split ';' | Where-Object { $_ }
$onPath = $entries | Where-Object { [Environment]::ExpandEnvironmentVariables($_).TrimEnd('\') -eq $dir.TrimEnd('\') }
if (-not $onPath) {
    $kind = if ($userPath) { $key.GetValueKind('Path') } else { 'ExpandString' }
    $key.SetValue('Path', (@($entries) + $dir) -join ';', $kind)
    # Writing any user variable broadcasts WM_SETTINGCHANGE, which the registry call does not.
    [Environment]::SetEnvironmentVariable('ISLES_INSTALL_NOTIFY', $null, 'User')
    $env:Path = "$env:Path;$dir"
}
$key.Close()

Write-Output "isles installed to $(Join-Path $dir 'isles.exe')"
if (-not $onPath) { Write-Output 'Open a new terminal, then run: isles login' }
