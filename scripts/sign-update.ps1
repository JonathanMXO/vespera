#requires -Version 5.1
# SPDX-License-Identifier: GPL-3.0-or-later
# Describes and signs a release for the launcher's updates (launcher\Update.cs). Writes, beside the ZIP:
#   vespera-update.txt      version, tag, zip, size, sha256 and notes (key=value lines; line breaks as \n)
#   vespera-update.txt.sig  the text's RSA-SHA256 signature in base64, made with the project's private key
# The ZIP and both files are then uploaded as the release's assets (by hand, after checking them). The private
# key stays outside the repository; the signature is checked here against the public key the launcher carries,
# so a text signed with another key is never written.
#   .\scripts\sign-update.ps1 -Zip target\release-pkg\Vespera-windows-x64.zip -Version 1.2.5 -Tag v1.2.5 -Notes "..."
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Zip,
    [Parameter(Mandatory = $true)][string]$Version,
    [string]$Tag = ('v' + $Version),
    [string]$Notes = '',
    [string]$KeyPath = 'D:\GAME_TITLE_DEV\keys\vespera-update-key.xml'
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot

# The same rules the launcher reads the text with (Updater.Parse).
$Version = $Version -replace '^[vV]', ''
if ($Version -notmatch '^\d+(\.\d+){1,3}(-[A-Za-z0-9.]+)?$') { throw "Not a version: $Version" }
if ($Tag -notmatch '^[A-Za-z0-9._-]{1,64}$') { throw "Not a tag: $Tag" }
$zipFile = Get-Item -LiteralPath $Zip
if ($zipFile.Name -notmatch '^[A-Za-z0-9._-]{1,128}\.zip$') { throw "Not a release ZIP name: $($zipFile.Name)" }
if ($zipFile.Length -le 0 -or $zipFile.Length -gt 2GB) { throw "Unexpected ZIP size: $($zipFile.Length)" }
if (-not (Test-Path -LiteralPath $KeyPath)) { throw "No private key at $KeyPath" }

# The package says the same version, or the launcher would offer it again after installing it.
Add-Type -AssemblyName System.IO.Compression.FileSystem
$archive = [IO.Compression.ZipFile]::OpenRead($zipFile.FullName)
try {
    $entry = $archive.GetEntry('VERSION')
    if (-not $entry) { throw 'The ZIP has no VERSION entry: package it with -Version.' }
    $reader = New-Object IO.StreamReader($entry.Open())
    try { $inside = $reader.ReadToEnd().Trim() } finally { $reader.Dispose() }
    if ($inside -cne $Version) { throw "The ZIP's VERSION is '$inside', not '$Version'." }
    if (-not $archive.GetEntry('vespera-launcher.exe')) { throw 'The ZIP holds no vespera-launcher.exe.' }
} finally { $archive.Dispose() }

$sha = (Get-FileHash -LiteralPath $zipFile.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
$oneLine = ($Notes -replace "`r`n", "`n" -replace "`r", "`n").Trim() -replace "`n", '\n'
$text = "version=$Version`ntag=$Tag`nzip=$($zipFile.Name)`nsize=$($zipFile.Length)`nsha256=$sha`nnotes=$oneLine`n"
$bytes = [Text.Encoding]::UTF8.GetBytes($text)

$rsa = New-Object Security.Cryptography.RSACryptoServiceProvider
try {
    $rsa.PersistKeyInCsp = $false
    $rsa.FromXmlString([IO.File]::ReadAllText($KeyPath))
    if ($rsa.PublicOnly) { throw "$KeyPath holds no private key." }
    $signature = $rsa.SignData($bytes, 'SHA256')
} finally { $rsa.Dispose() }

# Checked with the launcher's own public key, as a player's launcher will.
$source = [IO.File]::ReadAllText((Join-Path $repo 'launcher\Update.cs'))
$public = [regex]::Match($source, 'PublicKey = "(<RSAKeyValue>.*?</RSAKeyValue>)"').Groups[1].Value
if (-not $public) { throw 'No public key found in launcher\Update.cs.' }
$check = New-Object Security.Cryptography.RSACryptoServiceProvider
try {
    $check.PersistKeyInCsp = $false
    $check.FromXmlString($public)
    if (-not $check.VerifyData($bytes, 'SHA256', $signature)) { throw "The key at $KeyPath is not the one launcher\Update.cs trusts." }
} finally { $check.Dispose() }

$dir = $zipFile.DirectoryName
$textPath = Join-Path $dir 'vespera-update.txt'
[IO.File]::WriteAllBytes($textPath, $bytes)
[IO.File]::WriteAllText("$textPath.sig", [Convert]::ToBase64String($signature), [Text.Encoding]::ASCII)
"Signed $($zipFile.Name) $Version ($Tag), $($zipFile.Length) bytes, SHA-256 $sha"
"Upload as the release's assets: $($zipFile.FullName), $textPath, $textPath.sig"
