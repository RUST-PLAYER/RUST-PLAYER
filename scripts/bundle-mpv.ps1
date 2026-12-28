$ErrorActionPreference = 'Stop'

$headers = @{ 'User-Agent' = 'rust-player-build' }
if ($env:GITHUB_TOKEN) { $headers['Authorization'] = "Bearer $env:GITHUB_TOKEN" }

$release = Invoke-RestMethod `
  -Uri 'https://api.github.com/repos/shinchiro/mpv-winbuild-cmake/releases/latest' `
  -Headers $headers
$asset = $release.assets |
  Where-Object { $_.name -match '^mpv-x86_64-\d{8}-git-.*\.7z$' } |
  Select-Object -First 1
if (-not $asset) {
  throw 'The latest mpv release has no compatible x86_64 runtime archive.'
}

$tempRoot = Join-Path ([System.IO.Path]::GetTempPath()) "rust-player-mpv-$($release.tag_name)"
$archive = Join-Path $tempRoot $asset.name
$extractRoot = Join-Path $tempRoot 'unpacked'
$destination = Join-Path $PSScriptRoot '..\src-tauri\resources\mpv'
New-Item -ItemType Directory -Force -Path $tempRoot, $extractRoot, $destination | Out-Null
Invoke-WebRequest -Uri $asset.browser_download_url -OutFile $archive

if ($asset.digest -match '^sha256:(.+)$') {
  $actual = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
  if ($actual -ne $Matches[1].ToLowerInvariant()) {
    throw "The downloaded mpv archive does not match GitHub's SHA-256 digest."
  }
}

$sevenZip = Join-Path $PSScriptRoot '..\node_modules\7zip-bin\win\x64\7za.exe'
if (-not (Test-Path -LiteralPath $sevenZip)) {
  $sevenZip = 'C:\Program Files\7-Zip\7z.exe'
}
if (-not (Test-Path -LiteralPath $sevenZip)) {
  $systemSevenZip = Get-Command 7z, 7za, 7zz -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($systemSevenZip) {
    $sevenZip = $systemSevenZip.Source
  } else {
    throw 'Install dependencies with npm ci before bundling the mpv runtime.'
  }
}
& $sevenZip x $archive "-o$extractRoot" -y | Out-Null
if ($LASTEXITCODE -ne 0) {
  throw 'Could not unpack the mpv runtime archive.'
}

$player = Get-ChildItem -LiteralPath $extractRoot -File -Filter 'mpv.exe' -Recurse | Select-Object -First 1
if (-not $player) {
  throw 'The mpv runtime archive did not contain mpv.exe.'
}
Get-ChildItem -LiteralPath $player.Directory.FullName -Force | Copy-Item -Destination $destination -Recurse -Force
$bundledPlayer = Join-Path $destination 'mpv.exe'
& $bundledPlayer --version *> $null
if ($LASTEXITCODE -ne 0) {
  throw 'The bundled mpv runtime failed its version check.'
}
Write-Host "Bundled and verified mpv runtime from $($asset.name)"
