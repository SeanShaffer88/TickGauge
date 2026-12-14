# Build a local candidate. This script does not tag, upload, or run Setup.
param(
    [Parameter(Mandatory)][string]$CompilerPath,
    [Parameter(Mandatory)][string]$OutputDir
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$root = Split-Path -Parent $PSScriptRoot
$compiler = (Resolve-Path -LiteralPath $CompilerPath).ProviderPath
$compilerCommit = '4528d418700153e959eda10ba49123bf7f8187c5'
$compilerHash = '93bb9c7530b07c6a3463f224e442a752049a630812f0f2c96d2397a9f38cb3f1'
if ((Get-FileHash -LiteralPath $compiler -Algorithm SHA256).Hash -ine $compilerHash) {
    throw 'The installer compiler does not match the pinned release asset.'
}

function Invoke-Compiler([string[]]$CommandArgs) {
    # The pack tool has a Windows GUI subsystem. Wait for it to finish
    # explicitly so inspect never races the creation of Setup.
    $options = [Diagnostics.ProcessStartInfo]::new($compiler)
    $options.UseShellExecute = $false
    $options.CreateNoWindow = $true
    $options.RedirectStandardOutput = $true
    $options.RedirectStandardError = $true
    foreach ($arg in $CommandArgs) { $options.ArgumentList.Add($arg) }
    $run = [Diagnostics.Process]::Start($options)
    try {
        $stdout = $run.StandardOutput.ReadToEndAsync()
        $stderr = $run.StandardError.ReadToEndAsync()
        if (-not $run.WaitForExit(120000)) {
            $run.Kill()
            $run.WaitForExit()
            throw 'The installer compiler did not finish within two minutes.'
        }
        if ($run.ExitCode -ne 0) {
            throw "Installer compiler exit $($run.ExitCode): $($stderr.GetAwaiter().GetResult())"
        }
        return $stdout.GetAwaiter().GetResult()
    } finally {
        $run.Dispose()
    }
}

$out = [IO.Path]::GetFullPath($OutputDir)
if (Test-Path -LiteralPath $out) { throw 'Choose a new output folder.' }
$source = git -C $root rev-parse --verify HEAD
if (git -C $root status --porcelain --untracked-files=normal) {
    throw 'Build from a clean TickGauge checkout.'
}
$cargoText = Get-Content -LiteralPath (Join-Path $root 'Cargo.toml') -Raw
$manifest = Join-Path $PSScriptRoot 'installer.toml'
$match = [regex]::Match($cargoText, '(?m)^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"')
if (-not $match.Success) { throw 'Cannot read the TickGauge package version.' }
$version = $match.Groups[1].Value
$manifestText = Get-Content -LiteralPath $manifest -Raw
if ($manifestText -notmatch ('(?m)^version\s*=\s*"' + [regex]::Escape($version) + '"\s*$')) {
    throw 'The app and installer versions do not match.'
}

New-Item -ItemType Directory -Path $out | Out-Null
$work = Join-Path $out 'work'
$payload = Join-Path $work 'payload'
New-Item -ItemType Directory -Path $payload -Force | Out-Null
$oldTarget = $env:CARGO_TARGET_DIR
Push-Location -LiteralPath $root
try {
    $env:CARGO_TARGET_DIR = Join-Path $work 'target'
    cargo build --locked --release --features gui --target x86_64-pc-windows-msvc --manifest-path (Join-Path $root 'Cargo.toml') --jobs 3
    $original = Join-Path $env:CARGO_TARGET_DIR 'x86_64-pc-windows-msvc\release\buildbench.exe'
    Copy-Item -LiteralPath $original -Destination $payload
    $launcher = Join-Path $PSScriptRoot 'shortcut.rs'
    rustc --edition 2021 --target x86_64-pc-windows-msvc -C target-feature=+crt-static -C opt-level=2 $launcher -o (Join-Path $work 'TickGauge.exe')
    rustc --edition 2021 --target x86_64-pc-windows-msvc -C target-feature=+crt-static -C opt-level=2 --cfg cli_help $launcher -o (Join-Path $work 'TickGauge-CLI.exe')
    Copy-Item -LiteralPath (Join-Path $work 'TickGauge.exe'),(Join-Path $work 'TickGauge-CLI.exe') -Destination $payload
} finally {
    $env:CARGO_TARGET_DIR = $oldTarget
    Pop-Location
}

$setup = Join-Path $out "TickGauge-v$version-x64-Setup.exe"
$zip = Join-Path $out 'TickGauge-Portable.zip'
$null = Invoke-Compiler @('pack', '--manifest', $manifest, '--payload', $payload, '--stub', $compiler, '--out', $setup, '--json')
$infoRaw = Invoke-Compiler @('inspect', $setup, '--json')
$info = $infoRaw | ConvertFrom-Json
$setupHash = (Get-FileHash -LiteralPath $setup -Algorithm SHA256).Hash.ToLowerInvariant()
if (-not $info.bundle -or -not $info.crc_ok -or $info.sha256 -ne $setupHash -or
    $info.program_name -ne 'TickGauge' -or $info.version -ne $version -or
    $info.exe_name -ne 'TickGauge.exe') {
    throw 'The packed installer does not match the manifest.'
}
$expectedPayload = @('buildbench.exe', 'TickGauge-CLI.exe', 'TickGauge.exe')
if (Compare-Object ($info.payload.path | Sort-Object) ($expectedPayload | Sort-Object) -CaseSensitive) {
    throw 'The installer payload has unexpected files.'
}
$infoRaw | Set-Content -LiteralPath (Join-Path $out 'setup-inspect.json') -Encoding utf8
Compress-Archive -LiteralPath (Join-Path $payload 'buildbench.exe') -DestinationPath $zip
$zipHash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
@("$setupHash  $(Split-Path -Leaf $setup)", "$zipHash  $(Split-Path -Leaf $zip)") |
    Set-Content -LiteralPath (Join-Path $out 'SHA256SUMS.txt') -Encoding ascii
if ((git -C $root rev-parse --verify HEAD) -cne $source -or
    (git -C $root status --porcelain --untracked-files=normal)) {
    throw 'The TickGauge source changed while the packages were built.'
}
[ordered]@{
    source_commit = $source
    version = $version
    compiler_commit = $compilerCommit
    pack_tool_sha256 = $compilerHash
    stub_sha256 = $compilerHash
    setup_sha256 = $setupHash
    portable_sha256 = $zipHash
    installer_test = 'Not run'
} | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $out 'candidate.json') -Encoding utf8
Write-Output "Staged without publishing: $out"
