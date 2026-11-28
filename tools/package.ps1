# Builds a MotionEQ release into dist\ (same shape as MotionLaunch's):
#   MotionEQ.exe, motioneq-installer.exe, motioneq_apo.dll, README.txt,
#   THIRD-PARTY-NOTICES.txt, MotionEQ-v<version>-windows-x64.zip,
#   SHA256SUMS.txt, motion-eq.png (catalogue icon) and catalogue-entry.json
#   (ready to paste into the Motion catalogue; size and SHA-256 filled in).
# The version comes from the workspace Cargo.toml. Run from anywhere:
#   .\tools\package.ps1
# Quit MotionEQ first if it's running from dist\ (the exe is replaced).

$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$dist = Join-Path (Get-Location) 'dist'
$zipName = "MotionEQ-v$version-windows-x64.zip"
Write-Host "Packaging MotionEQ $version"

$running = Get-Process MotionEQ -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$dist\*" }
if ($running) { throw "MotionEQ is running from dist\. Quit it from the tray first." }
New-Item -ItemType Directory -Force $dist | Out-Null

# cargo prints progress on stderr: don't let PowerShell treat that as an error.
$ErrorActionPreference = 'Continue'
cargo test --workspace --release 2>&1 | ForEach-Object { "$_" } | Where-Object { $_ -match 'test result|error' }
if ($LASTEXITCODE -ne 0) { throw "Tests failed: nothing was packaged." }
cargo build --release 2>&1 | ForEach-Object { "$_" } | Where-Object { $_ -match '^error|Finished' }
if ($LASTEXITCODE -ne 0) { throw "Build failed." }
# The engine must pass its self-test (loaded and driven like Windows does).
& target\release\motioneq-installer.exe selftest | Select-Object -Last 1
if ($LASTEXITCODE -ne 0) { throw "The engine failed its self-test: nothing was packaged." }
cargo run --release -q -p motioneq --example icon_png -- (Join-Path $dist 'motion-eq.png') 2>&1 | Out-Null
$ErrorActionPreference = 'Stop'

$older = Get-ChildItem $dist -Filter 'MotionEQ-v*-windows-x64.zip' | Where-Object { $_.Name -ne $zipName }
if ($older) {
    New-Item -ItemType Directory -Force (Join-Path $dist 'previous') | Out-Null
    $older | Move-Item -Destination (Join-Path $dist 'previous') -Force
}

$files = @('MotionEQ.exe', 'motioneq-installer.exe', 'motioneq_apo.dll')
foreach ($f in $files) { Copy-Item (Join-Path target\release $f) $dist -Force }
$utf8 = New-Object System.Text.UTF8Encoding $false
[IO.File]::WriteAllText((Join-Path $dist 'README.txt'), ([IO.File]::ReadAllText((Resolve-Path tools\release-readme.txt), $utf8)).Replace('{VERSION}', $version), $utf8)

# Third-party notices: every crate compiled into the three files (normal
# dependencies, Windows x64), with its declared licence. Our own crates are left out.
$meta = cargo metadata --format-version 1 --filter-platform x86_64-pc-windows-msvc 2>$null | Out-String | ConvertFrom-Json
$packages = @{}; foreach ($p in $meta.packages) { $packages[$p.id] = $p }
$nodes = @{}; foreach ($n in $meta.resolve.nodes) { $nodes[$n.id] = $n }
$seen = @{}; $queue = New-Object System.Collections.Queue
foreach ($root in @('motioneq', 'motioneq-installer', 'motioneq-apo')) {
    $queue.Enqueue(($meta.packages | Where-Object { $_.name -eq $root }).id)
}
while ($queue.Count -gt 0) {
    $id = $queue.Dequeue()
    if ($seen.ContainsKey($id)) { continue }
    $seen[$id] = $true
    foreach ($d in $nodes[$id].deps) {
        if ($d.dep_kinds | Where-Object { $null -eq $_.kind }) { $queue.Enqueue($d.pkg) }
    }
}
$lines = @("MotionEQ $version - third-party software", '',
    'MotionEQ.exe, motioneq-installer.exe and motioneq_apo.dll include the following open-source Rust crates.',
    'Each is used under the licence shown (as declared by the crate).',
    'Full licence texts: https://crates.io/crates/<name> or each crate''s repository.', '')
$crates = $seen.Keys | ForEach-Object { $packages[$_] } | Where-Object { $_.source } | Sort-Object name, version
foreach ($c in $crates) {
    $lines += "$($c.name) $($c.version)"
    $lines += "    Licence: $(if ($c.license) { $c.license } else { 'see repository' })"
    if ($c.repository) { $lines += "    $($c.repository)" }
}
[IO.File]::WriteAllLines((Join-Path $dist 'THIRD-PARTY-NOTICES.txt'), $lines, $utf8)

$zip = Join-Path $dist $zipName
if (Test-Path $zip) { Remove-Item $zip }
$inZip = ($files + @('README.txt', 'THIRD-PARTY-NOTICES.txt')) | ForEach-Object { Join-Path $dist $_ }
Compress-Archive -Path $inZip -DestinationPath $zip

$sums = foreach ($f in @($zipName) + $files) { "$((Get-FileHash (Join-Path $dist $f) -Algorithm SHA256).Hash)  $f" }
[IO.File]::WriteAllLines((Join-Path $dist 'SHA256SUMS.txt'), $sums, $utf8)

# The catalogue entry, with this build's size and hash.
$zipInfo = Get-Item $zip
$sha = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
$today = Get-Date -Format 'yyyy-MM-dd'
$entry = [IO.File]::ReadAllText((Resolve-Path tools\catalogue-entry.template.json), $utf8)
$entry = $entry.Replace('{VERSION}', $version).Replace('{DATE}', $today).Replace('{SIZE}', "$($zipInfo.Length)").Replace('{SHA256}', $sha)
[IO.File]::WriteAllText((Join-Path $dist 'catalogue-entry.json'), $entry, $utf8)

Write-Host ""
Write-Host "Done: $dist"
Get-ChildItem $dist -File | Format-Table Name, Length -AutoSize
Write-Host "To publish: tag v$version, create the GitHub release, upload the zip (and the other files),"
Write-Host "sign it for MotionHub (motion-sign release ...), copy motion-eq.png to the catalogue's icons\,"
Write-Host "and paste catalogue-entry.json into catalogue.json's apps list."
