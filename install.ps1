[CmdletBinding()]
param(
    [string]$Repo = $env:HONGQI_ARCHIVE_REPO,
    [string]$Version = 'latest',
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA 'hongqi-archive'),
    [string]$LocalReleaseDir,
    [switch]$WithScans,
    [switch]$SkipMcpConfig,
    [switch]$NoSelfTest,
    [ValidateNotNullOrEmpty()]
    [string]$DataVersion = $env:HONGQI_ARCHIVE_DATA_VERSION
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 2.0
if (-not $Repo) { $Repo = 'Oranger579/hongqi-archive' }
$tagPattern = 'v[0-9]+\.[0-9]+\.[0-9]+(?:[-.][0-9A-Za-z.-]+)?'
$defaultDataTag = 'v0.2.0'
$utf8 = [Text.UTF8Encoding]::new($false, $true)
$nl = [Environment]::NewLine

function Get-LatestLocalTag([string]$Prefix, [string]$Suffix) {
    $pattern = '^' + [regex]::Escape($Prefix) + '(v([0-9]+)\.([0-9]+)\.([0-9]+))' + [regex]::Escape($Suffix) + '\z'
    $candidates = foreach ($asset in Get-ChildItem -LiteralPath $LocalReleaseDir -File -Filter "$Prefix*$Suffix") {
        if ($asset.Name -cmatch $pattern) {
            [pscustomobject]@{
                Tag = $Matches[1]
                Major = [bigint]::Parse($Matches[2])
                Minor = [bigint]::Parse($Matches[3])
                Patch = [bigint]::Parse($Matches[4])
            }
        }
    }
    $latest = $candidates | Sort-Object Major, Minor, Patch -Descending | Select-Object -First 1
    if ($latest) { return $latest.Tag }
}

function Get-LatestOnlineTag {
    $url = [uri]"https://github.com/$Repo/releases/latest"
    $response = $null
    try {
        $request = [Net.HttpWebRequest][Net.WebRequest]::Create($url)
        $request.AllowAutoRedirect = $false
        $request.UserAgent = 'hongqi-archive-installer'
        $request.Timeout = 15000
        $response = $request.GetResponse()
        $location = $response.Headers['Location']
        $target = $null
        if ([int]$response.StatusCode -in @(301, 302, 303, 307, 308) -and $location -and
            [uri]::TryCreate($url, $location, [ref]$target) -and $target.Scheme -eq 'https' -and
            $target.Host -eq 'github.com' -and $target.AbsoluteUri -cmatch "/releases/tag/($tagPattern)\z") {
            Write-Verbose "Resolved latest via GitHub web redirect: $($target.AbsoluteUri)"
            return $Matches[1]
        }
    } catch [Net.WebException] {
        if ($_.Exception.Response) { $_.Exception.Response.Dispose() }
        Write-Verbose "GitHub web request failed: $($_.Exception.Message)"
    } finally {
        if ($response) { $response.Dispose() }
    }

    Write-Verbose 'GitHub web redirect did not return a release tag; trying the REST API.'
    try {
        $release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/latest" -UserAgent 'hongqi-archive-installer' -TimeoutSec 15
        if ($release.tag_name -cmatch "^$tagPattern\z") { return $release.tag_name }
        $reason = 'REST API returned an invalid release tag.'
    } catch {
        $reason = $_.Exception.Message
    }
    throw "Could not resolve latest via GitHub web redirect or REST API: $reason Pass -Version <TAG> or use -LocalReleaseDir."
}

function Get-DataTag([string]$Tag) {
    if ($DataVersion) { return $DataVersion }
    if ($LocalReleaseDir) {
        foreach ($candidate in @($Tag, $defaultDataTag)) {
            $asset = Join-Path $LocalReleaseDir "hongqi-archive-db-$candidate.zip"
            if (Test-Path -LiteralPath $asset -PathType Leaf) { return $candidate }
        }
        $latest = Get-LatestLocalTag 'hongqi-archive-db-' '.zip'
        if ($latest) { return $latest }
        throw 'No local database ZIP found. Supply a database package and its checksum, or pass -DataVersion with its exact tag.'
    }
    return $defaultDataTag
}

function Get-VerifiedAsset([string]$Name, [string]$Tag, [string]$DownloadDir) {
    if ($LocalReleaseDir) {
        $asset = Join-Path $LocalReleaseDir $Name
    } else {
        $asset = Join-Path $DownloadDir $Name
        $previousProgress = $ProgressPreference
        try {
            $ProgressPreference = 'SilentlyContinue'
            foreach ($file in @($Name, "$Name.sha256")) {
                $target = Join-Path $DownloadDir $file
                $part = "$target.part"
                $options = @{
                    Uri = "https://github.com/$Repo/releases/download/$Tag/$file"
                    UserAgent = 'hongqi-archive-installer'
                    OutFile = $part
                    UseBasicParsing = $true
                }
                for ($attempt = 1; $attempt -le 3; $attempt++) {
                    try {
                        Invoke-WebRequest @options
                        [IO.File]::Move($part, $target)
                        break
                    } catch {
                        if ($attempt -eq 3) {
                            throw "Could not download $file after 3 attempts: $($_.Exception.Message) Check -Version and -DataVersion or use -LocalReleaseDir."
                        }
                        Write-Warning "Download attempt $attempt failed for $file; retrying."
                    } finally {
                        [IO.File]::Delete($part)
                    }
                    Start-Sleep -Seconds @(2, 5)[$attempt - 1]
                }
            }
        } finally {
            $ProgressPreference = $previousProgress
        }
    }
    $sidecar = [IO.File]::ReadAllText("$asset.sha256").Trim()
    if ($sidecar -cnotmatch ('^([0-9a-fA-F]{64}) [ *]' + [regex]::Escape($Name) + '$')) {
        throw "Invalid SHA-256 sidecar for $Name"
    }
    $expected = $Matches[1]
    $stream = [IO.File]::OpenRead($asset)
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
        $actual = [BitConverter]::ToString($sha.ComputeHash($stream)).Replace('-', '')
    } finally {
        $sha.Dispose()
        $stream.Dispose()
    }
    if ($actual -ine $expected) {
        throw "SHA-256 mismatch for $Name"
    }
    Write-Host "SHA-256 OK: $Name"
    return $asset
}

function Expand-ReleaseZip([string]$Archive, [string]$Destination, [string]$OnlyMember) {
    $zip = [IO.Compression.ZipFile]::OpenRead($Archive)
    try {
        $count = 0
        foreach ($entry in $zip.Entries) {
            $name = $entry.FullName
            if ($OnlyMember) {
                if ($name -cne $OnlyMember) { continue }
                $output = Join-Path $Destination $OnlyMember
            } else {
                if ($name -ceq 'scans/') { continue }
                if ($name -cnotmatch '^scans/([^/\\:*?"<>|\x00-\x1f\x7f]+\.pdf)$' -or $name.Contains('..')) {
                    throw "Unsafe member in scans ZIP: $name"
                }
                $output = Join-Path (Join-Path $Destination 'scans') $Matches[1]
            }
            if ($entry.Length -eq 0) { throw "Empty ZIP member: $name" }
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $output, $false)
            $count++
        }
        if ($count -eq 0) { throw "Required files missing in $Archive" }
    } finally {
        $zip.Dispose()
    }
}

function Assert-OrdinaryItem([string]$Path, [bool]$Directory) {
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
    if ($item -and (($item.PSIsContainer -ne $Directory) -or
        (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0))) {
        throw "Expected an ordinary file or directory: $Path"
    }
}

function Test-Installation([string]$Directory) {
    $binary = Join-Path $Directory 'redflag.exe'
    $previous = $env:REDFLAG_DATABASE
    $encoding = [Console]::OutputEncoding
    try {
        $env:REDFLAG_DATABASE = Join-Path $Directory 'redflag.sqlite3'
        [Console]::OutputEncoding = $utf8
        $keyword = -join ([char[]](0x5168, 0x6c11, 0x56fd, 0x5bb6))
        $response = & $binary search $keyword --json
        if ($LASTEXITCODE -ne 0) { throw 'redflag search self-test failed' }
        $result = ($response -join $nl) | ConvertFrom-Json
        if ($result.total -lt 1) { throw 'redflag search self-test found no articles' }
        Write-Host "Search self-test OK: $($result.total) articles"
    } finally {
        [Console]::OutputEncoding = $encoding
        $env:REDFLAG_DATABASE = $previous
    }
}

# Locate the values to edit without reserializing unrelated client settings.
$jsonTokens = [regex]'"(?:\\.|[^"\\])*"|[{}\[\],:]|[^\s{}\[\],:"]+'
function Read-JsonMembers([string]$Text, [int]$Start) {
    $tokens = $jsonTokens.Matches($Text, $Start)
    if ($tokens.Count -eq 0 -or $tokens[0].Value -cne '{') { throw 'Expected a JSON object' }
    $members = [System.Collections.Generic.Dictionary[string,object]]::new([StringComparer]::Ordinal)
    for ($i = 1; $i -lt $tokens.Count;) {
        if ($tokens[$i].Value -ceq '}') {
            return [pscustomobject]@{ Members = $members; Close = $tokens[$i].Index }
        }
        if (-not $tokens[$i].Value.StartsWith('"') -or $tokens[$i+1].Value -cne ':') { throw 'Unsupported JSON object' }
        $key = (('{"name":' + $tokens[$i].Value + '}') | ConvertFrom-Json).name
        $i += 2
        $startValue = $tokens[$i].Index
        $depth = 0
        do {
            $token = $tokens[$i]
            if ($token.Value -in @('{','[')) { $depth++ }
            if ($token.Value -in @('}',']')) { $depth-- }
            $i++
        } while ($depth -gt 0 -and $i -lt $tokens.Count)
        $members.Add($key, [pscustomobject]@{ Start = $startValue; End = $token.Index + $token.Length })
        if ($i -lt $tokens.Count -and $tokens[$i].Value -ceq '}') { continue }
        if ($i + 1 -ge $tokens.Count -or $tokens[$i].Value -cne ',' -or $tokens[$i+1].Value -ceq '}') {
            throw 'Unsupported JSON separator'
        }
        $i++
    }
    throw 'Unclosed JSON object'
}

function Set-JsonMember([string]$Text, $Object, [string]$Name, [string]$Value) {
    if ($Object.Members.ContainsKey($Name)) {
        $span = $Object.Members[$Name]
        return $Text.Substring(0, $span.Start) + $Value + $Text.Substring($span.End)
    }
    $separator = if ($Object.Members.Count) { ',' } else { '' }
    return $Text.Insert($Object.Close, "$separator$nl  ""$Name"": $Value$nl")
}

function Merge-McpJson([string]$Text, [string]$Command) {
    $null = $Text | ConvertFrom-Json
    $root = Read-JsonMembers $Text 0
    $entry = "{""command"":$Command,""args"":[""mcp""]}"
    if (-not $root.Members.ContainsKey('mcpServers')) {
        return Set-JsonMember $Text $root 'mcpServers' "{""redflag"":$entry}"
    }
    $servers = Read-JsonMembers $Text $root.Members['mcpServers'].Start
    if (-not $servers.Members.ContainsKey('redflag')) {
        return Set-JsonMember $Text $servers 'redflag' $entry
    }
    $start = $servers.Members['redflag'].Start
    $server = Read-JsonMembers $Text $start
    $updated = Set-JsonMember $Text $server 'command' $Command
    return Set-JsonMember $updated (Read-JsonMembers $updated $start) 'args' '["mcp"]'
}

function Get-McpTomlUpdate([string]$Text, [string]$Command) {
    if ($Text.Contains('"""') -or $Text.Contains("'''") -or
        $Text -match '(?m)^[ \t]*(?:\[\[?[ \t]*)?"[^"\r\n]*\\' -or
        $Text -cmatch '(?m)^[ \t]*["'']?mcp_servers["'']?[ \t]*[.=]') {
        throw 'Complex TOML declarations require a manual merge'
    }
    $servers = '^[ \t]*\[\[?[ \t]*["'']?mcp_servers["'']?[ \t]*'
    $header = [regex]::Match($Text, "(?m)^[ \t]*\[[ \t]*[""']?mcp_servers[""']?[ \t]*\.[ \t]*[""']?redflag[""']?[ \t]*\][ \t]*(?:#[^\r\n]*)?(?:\r?\n|$)")
    if ($header.Success) {
        $start = $header.Index + $header.Length
        $next = ([regex]'(?m)^[ \t]*\[\[?[^\]\r\n]+\]\]?[ \t]*(?:#[^\r\n]*)?\r?$').Match($Text, $start)
        $end = if ($next.Success) { $next.Index } else { $Text.Length }
        $section = $Text.Substring($start, $end - $start)
        if ($section -cmatch '(?m)^[ \t]*["'']?url["'']?[ \t]*=') { throw 'Codex redflag uses a URL transport' }
        $updates = [ordered]@{ command = $Command; args = '["mcp"]' }
        foreach ($name in $updates.Keys) {
            $declaration = "(?m)^[ \t]*[""']?$name[""']?[ \t]*=[ \t]*"
            $literal = if ($name -eq 'command') { '"(?:\\.|[^"\\\r\n])*"|''[^''\r\n]*''' } else { '\[[^\]\r\n]*\]' }
            $value = [regex]::Match($section, "$declaration(?<value>$literal)(?=[ \t]*(?:#[^\r\n]*)?\r?$)")
            if ($value.Success) {
                $span = $value.Groups['value']
                $section = $section.Substring(0, $span.Index) + $updates[$name] + $section.Substring($span.Index + $span.Length)
            } elseif ($section -cmatch $declaration) {
                throw "Codex redflag has a complex $name value"
            } else {
                $section += "$nl$name = $($updates[$name])$nl"
            }
        }
        $separator = if ($header.Value.EndsWith($nl) -or $header.Value.EndsWith([string][char]10)) { '' } else { $nl }
        return $Text.Substring(0, $start) + $separator + $section + $Text.Substring($end)
    }
    if ($Text -cmatch "(?m)$servers\.[ \t]*[""']?redflag[""']?[ \t]*(?:\.|\])" -or
        ($Text -cmatch "(?m)$servers\]" -and $Text -cmatch '(?m)^[ \t]*["'']?redflag["'']?[ \t]*[.=]')) {
        throw 'Complex Codex redflag declaration requires a manual merge'
    }
    return "$Text$nl$nl[mcp_servers.redflag]$nl" + "command = $Command$nl" + "args = [""mcp""]$nl"
}

function Show-McpConfig([string]$Command) {
    Write-Host 'JSON (Antigravity / Claude Desktop / Cursor):'
    Write-Host "{""mcpServers"":{""redflag"":{""command"":$Command,""args"":[""mcp""]}}}"
    Write-Host 'Codex (TOML):'
    Write-Host '[mcp_servers.redflag]'
    Write-Host "command = $Command"
    Write-Host 'args = ["mcp"]'
}

function Write-McpClients([string]$Binary) {
    $command = ConvertTo-Json -InputObject $Binary -Compress
    $configs = @()
    if ($env:USERPROFILE) {
        $configs += Join-Path $env:USERPROFILE '.gemini\config\mcp_config.json'
        $configs += Join-Path $env:USERPROFILE '.cursor\mcp.json'
        $configs += Join-Path $env:USERPROFILE '.codex\config.toml'
    }
    if ($env:APPDATA) { $configs += Join-Path $env:APPDATA 'Claude\claude_desktop_config.json' }
    $found = $false
    $manual = $false
    foreach ($path in $configs) {
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { continue }
        $found = $true
        $temporary = "$path.$([guid]::NewGuid().ToString('N')).part"
        try {
            Assert-OrdinaryItem $path $false
            $reader = [IO.StreamReader]::new($path, $utf8, $true)
            try {
                $old = $reader.ReadToEnd()
                $encoding = $reader.CurrentEncoding
            } finally { $reader.Dispose() }
            if ($path.EndsWith('.toml')) {
                $next = Get-McpTomlUpdate $old $command
            } else {
                $next = Merge-McpJson $old $command
                $null = $next | ConvertFrom-Json
            }
            if ($next -ceq $old) { continue }
            $backup = "$path.bak"
            if ([IO.File]::Exists($backup)) { $backup = "$path.$([guid]::NewGuid().ToString('N')).bak" }
            [IO.File]::WriteAllText($temporary, $next, $encoding)
            if ([IO.File]::ReadAllText($path, $encoding) -cne $old) { throw 'Configuration changed during install' }
            [IO.File]::Copy($path, $backup, $false)
            [IO.File]::Replace($temporary, $path, [NullString]::Value)
            Write-Host "Configured $path (backup: $backup)"
        } catch {
            Write-Warning ("Could not merge {0}: {1}" -f $path, $_)
            $manual = $true
        } finally {
            if ([IO.File]::Exists($temporary)) { [IO.File]::Delete($temporary) }
        }
    }
    if (-not $found -or $manual) { Show-McpConfig $command }
}

if ([Environment]::OSVersion.Platform -ne 'Win32NT' -or
    ($env:PROCESSOR_ARCHITECTURE -ne 'AMD64' -and $env:PROCESSOR_ARCHITEW6432 -ne 'AMD64')) {
    throw 'This installer targets Windows x64. Other platforms can build with cargo build --release.'
}
if ($Repo -cnotmatch '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$' -or $Repo -match '(^|/)\.{1,2}(/|$)') {
    throw 'Repo must be OWNER/REPOSITORY'
}
if ($LocalReleaseDir) {
    $LocalReleaseDir = (Resolve-Path -LiteralPath $LocalReleaseDir).ProviderPath
} elseif ($PSVersionTable.PSEdition -eq 'Desktop') {
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
}
$tag = $Version
if ($tag -eq 'latest') {
    if ($LocalReleaseDir) {
        $tag = Get-LatestLocalTag 'hongqi-archive-' '-windows-x64.zip'
        if (-not $tag) { throw 'No local stable Windows program package found. Pass -Version with its exact tag.' }
    } else {
        $tag = Get-LatestOnlineTag
    }
}
if ($tag -cnotmatch "^$tagPattern\z") { throw "Invalid release tag: $tag" }
$dataTag = Get-DataTag $tag
if ($dataTag -cnotmatch "^$tagPattern\z") { throw "Invalid data release tag: $dataTag" }
$InstallDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($InstallDir)
$InstallDir = $InstallDir.TrimEnd('\', '/')
$parent = [IO.Path]::GetDirectoryName($InstallDir)
if (-not $parent -or $InstallDir -match '^[A-Za-z]:$') { throw 'Choose a dedicated installation directory' }
$null = [IO.Directory]::CreateDirectory($parent)
$stage = Join-Path $parent ".hongqi-stage-$([guid]::NewGuid().ToString('N'))"
$null = [IO.Directory]::CreateDirectory($stage)
$retainStage = $false

try {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $download = Join-Path $stage 'download'
    $payload = Join-Path $stage 'payload'
    $backupDir = Join-Path $stage 'backup'
    foreach ($dir in @($download, $payload, $backupDir)) { $null = [IO.Directory]::CreateDirectory($dir) }
    $program = Get-VerifiedAsset "hongqi-archive-$tag-windows-x64.zip" $tag $download
    $database = Get-VerifiedAsset "hongqi-archive-db-$dataTag.zip" $dataTag $download
    Expand-ReleaseZip $program $payload 'redflag.exe'
    Expand-ReleaseZip $database $payload 'redflag.sqlite3'
    $files = @('redflag.exe', 'redflag.sqlite3')
    if ($WithScans) {
        $scansZip = Get-VerifiedAsset "hongqi-archive-scans-$dataTag.zip" $dataTag $download
        $null = [IO.Directory]::CreateDirectory((Join-Path $payload 'scans'))
        Expand-ReleaseZip $scansZip $payload ''
        $files += @(Get-ChildItem -LiteralPath (Join-Path $payload 'scans') -File | ForEach-Object { "scans\$($_.Name)" })
    }
    if (-not $NoSelfTest) { Test-Installation $payload }

    Assert-OrdinaryItem $InstallDir $true
    foreach ($suffix in @('-wal', '-shm', '-journal')) {
        if (Test-Path -LiteralPath (Join-Path $InstallDir "redflag.sqlite3$suffix")) {
            throw 'The installed database has an active journal. Close its clients before upgrading.'
        }
    }
    if ($WithScans) { Assert-OrdinaryItem (Join-Path $InstallDir 'scans') $true }
    foreach ($file in $files) { Assert-OrdinaryItem (Join-Path $InstallDir $file) $false }
    $null = [IO.Directory]::CreateDirectory($InstallDir)
    if ($WithScans) { $null = [IO.Directory]::CreateDirectory((Join-Path $InstallDir 'scans')) }
    $changes = [System.Collections.Generic.List[object]]::new()
    try {
        foreach ($file in $files) {
            $dest = Join-Path $InstallDir $file
            $saved = Join-Path $backupDir ([string]$changes.Count)
            $change = [pscustomobject]@{ Dest = $dest; Backup = $saved; Installed = $false }
            $changes.Add($change)
            if ([IO.File]::Exists($dest)) { [IO.File]::Move($dest, $saved) }
            [IO.File]::Move((Join-Path $payload $file), $dest)
            $change.Installed = $true
        }
    } catch {
        for ($i = $changes.Count - 1; $i -ge 0; $i--) {
            $change = $changes[$i]
            try {
                if ($change.Installed) { [IO.File]::Delete($change.Dest) }
                if ([IO.File]::Exists($change.Backup)) { [IO.File]::Move($change.Backup, $change.Dest) }
            } catch {
                $retainStage = $true
                Write-Warning "Could not restore $($change.Dest). Backup location: $($change.Backup)"
            }
        }
        throw
    }
    $binary = Join-Path $InstallDir 'redflag.exe'
    if (-not $SkipMcpConfig) { Write-McpClients $binary }
    Write-Host "Installed hongqi-archive $tag at $InstallDir"
    Write-Host "Run: & '$binary'"
} finally {
    if (-not $retainStage -and (Test-Path -LiteralPath $stage -PathType Container)) {
        $resolvedStage = (Resolve-Path -LiteralPath $stage).ProviderPath
        if ($resolvedStage -ieq $stage -and [IO.Path]::GetDirectoryName($resolvedStage) -ieq $parent) {
            Remove-Item -LiteralPath $resolvedStage -Recurse -Force
        }
    }
}
