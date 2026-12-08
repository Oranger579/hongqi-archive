#!/usr/bin/env bash
set -euo pipefail

repo=${HONGQI_ARCHIVE_REPO:-Oranger579/hongqi-archive}
version=latest
data_version=${HONGQI_ARCHIVE_DATA_VERSION:-}
default_data_tag='v0.2.0'
tag_pattern='v[0-9]+\.[0-9]+\.[0-9]+([-.][0-9A-Za-z.-]+)?'
install_dir=$HOME/.local/share/hongqi-archive
local_dir=
with_scans=0
skip_config=0
no_self_test=0

die() { printf 'hongqi-archive: %s\n' "$*" >&2; exit 1; }

while (($#)); do
    case $1 in
        --repo|--version|--data-version|--dir|--local-dir)
            (($# >= 2)) && [[ -n $2 ]] || die "missing value for $1"
            case $1 in
                --repo) repo=$2 ;;
                --version) version=$2 ;;
                --data-version) data_version=$2 ;;
                --dir) install_dir=$2 ;;
                --local-dir) local_dir=$2 ;;
            esac
            shift 2 ;;
        --with-scans) with_scans=1; shift ;;
        --skip-mcp-config) skip_config=1; shift ;;
        --no-self-test) no_self_test=1; shift ;;
        -h|--help)
            echo 'Usage: bash install.sh [--repo OWNER/REPO] [--version TAG|latest] [--data-version TAG] [--dir PATH]'
            echo '       [--local-dir PATH] [--with-scans] [--skip-mcp-config] [--no-self-test]'
            exit 0 ;;
        *) die "unknown option: $1" ;;
    esac
done

[[ $(uname -s) == Linux && $(uname -m) == x86_64 ]] ||
    die 'This installer targets Linux x86_64. Other architectures can build with cargo build --release.'
[[ $repo =~ ^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$ && ! $repo =~ (^|/)\.{1,2}(/|$) ]] ||
    die 'repo must be OWNER/REPOSITORY'
command -v sha256sum >/dev/null || die 'sha256sum is required'
command -v tar >/dev/null || die 'tar is required'
if ! command -v unzip >/dev/null && ! command -v python3 >/dev/null; then
    die 'Install unzip or python3 to unpack the database and scans.'
fi

fetch() {
    local target=$2 part=$2.part
    local -a downloader
    if command -v curl >/dev/null; then
        downloader=(curl --fail --silent --show-error --location --retry 2 --retry-delay 2
            --proto '=https' --proto-redir '=https' --user-agent hongqi-archive-installer --output "$part")
    elif command -v wget >/dev/null; then
        downloader=(wget --quiet --https-only --tries=3 --waitretry=2 --user-agent=hongqi-archive-installer -O "$part")
    else
        die 'Install curl or wget, or use --local-dir.'
    fi
    if "${downloader[@]}" "$1" && mv -fT -- "$part" "$target"; then
        return 0
    fi
    rm -f -- "$part"
    return 1
}

latest_web_tag() {
    local url="https://github.com/$repo/releases/latest" location headers
    if command -v curl >/dev/null; then
        location=$(curl --fail --silent --show-error --head --max-time 15 --proto '=https' \
            --user-agent hongqi-archive-installer --output /dev/null --write-out '%{redirect_url}' "$url") || return 1
    elif command -v wget >/dev/null; then
        # wget exits nonzero at the first redirect when following redirects is disabled.
        headers=$(wget --spider --server-response --max-redirect=0 --timeout=15 --tries=1 \
            --https-only --user-agent=hongqi-archive-installer "$url" 2>&1) || :
        location=$(awk '
            $1 ~ /^HTTP\// { redirect = ($2 ~ /^(301|302|303|307|308)$/) }
            redirect && tolower($1) == "location:" { sub(/\r$/, "", $2); print $2; exit }
        ' <<< "$headers")
        if [[ $location == /* && $location != //* ]]; then location="https://github.com$location"; fi
    else
        return 1
    fi
    [[ $location =~ ^https://github\.com/[^/]+/[^/]+/releases/tag/($tag_pattern)$ ]] || return 1
    printf '%s\n' "${BASH_REMATCH[1]}"
}

latest_api_tag() {
    local json=$stage/latest.json tag
    fetch "https://api.github.com/repos/$repo/releases/latest" "$json" || return 1
    if command -v python3 >/dev/null; then
        tag=$(python3 -c 'import json, sys; print(json.load(sys.stdin)["tag_name"])' < "$json") || return 1
    else
        tag=$(sed -nE 's/.*"tag_name"[[:space:]]*:[[:space:]]*"([^"]+)".*/\1/p' "$json" | sed -n '1p')
    fi
    [[ $tag =~ ^$tag_pattern$ ]] || return 1
    printf '%s\n' "$tag"
}

latest_local_tag() {
    local prefix=$1 suffix=$2 file tag
    local -a options=()
    for file in "$local_dir/$prefix"*"$suffix"; do
        [[ -f $file ]] || continue
        tag=${file##*/}
        tag=${tag#"$prefix"}
        tag=${tag%"$suffix"}
        [[ $tag =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] && options+=("$tag")
    done
    ((${#options[@]})) || return 1
    printf '%s\n' "${options[@]}" | LC_ALL=C sort -V | tail -n 1
}

if [[ -n $local_dir ]]; then
    local_dir=$(cd -- "$local_dir" && pwd -P)
fi
install_dir=$(realpath -ms -- "$install_dir")
[[ $install_dir != / && ! $install_dir =~ [[:cntrl:]] ]] || die 'Choose a dedicated installation directory'
parent=$(dirname -- "$install_dir")
mkdir -p -- "$parent"
parent=$(cd -- "$parent" && pwd -P)
install_dir="$parent/$(basename -- "$install_dir")"
stage=$(mktemp -d "$parent/.hongqi-stage.XXXXXXXX")
changes=()
committed=0

cleanup() {
    local result=$? i relative target backup keep=0
    if ((!committed)); then
        for ((i=${#changes[@]}-1; i>=0; i--)); do
            relative=${changes[i]}
            target="$install_dir/$relative"
            backup="$stage/backup/$i"
            if [[ ! -e $stage/payload/$relative ]] && ! rm -f -- "$target"; then keep=1; fi
            if [[ -e $backup ]] && ! mv -T -- "$backup" "$target"; then keep=1; fi
        done
    fi
    if ((keep)); then
        printf 'Could not fully restore the installation. Backups are in %s\n' "$stage/backup" >&2
    elif [[ $stage == "$parent"/.hongqi-stage.* && -d $stage && ! -L $stage ]]; then
        rm -rf -- "$stage"
    fi
    return "$result"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
mkdir -p -- "$stage/download" "$stage/payload/scans" "$stage/backup"

if [[ $version == latest ]]; then
    if [[ -n $local_dir ]]; then
        version=$(latest_local_tag 'hongqi-archive-' '-linux-x64.tar.gz') ||
            die 'No local stable Linux program package found. Pass --version with its exact tag.'
    else
        version=$(latest_web_tag) || version=$(latest_api_tag) ||
            die 'Could not resolve latest via GitHub web redirect or REST API. Pass --version <TAG> or use --local-dir.'
    fi
fi
[[ $version =~ ^$tag_pattern$ ]] || die "invalid release tag: $version"
if [[ -z $data_version ]]; then
    if [[ -z $local_dir ]]; then
        data_version=$default_data_tag
    elif [[ -f $local_dir/hongqi-archive-db-$version.zip ]]; then
        data_version=$version
    elif [[ -f $local_dir/hongqi-archive-db-$default_data_tag.zip ]]; then
        data_version=$default_data_tag
    else
        data_version=$(latest_local_tag 'hongqi-archive-db-' '.zip') ||
            die 'No local database ZIP found. Supply a database package and its checksum, or pass --data-version with its exact tag.'
    fi
fi
[[ $data_version =~ ^$tag_pattern$ ]] || die "invalid data release tag: $data_version"

verified_asset() {
    local name=$1 tag=$2 asset line expected actual
    if [[ -n $local_dir ]]; then
        asset="$local_dir/$name"
    else
        asset="$stage/download/$name"
        fetch "https://github.com/$repo/releases/download/$tag/$name" "$asset" ||
            die "could not download $name; check --version and --data-version or use --local-dir"
        fetch "https://github.com/$repo/releases/download/$tag/$name.sha256" "$asset.sha256" ||
            die "could not download $name.sha256; check --version and --data-version or use --local-dir"
    fi
    [[ -f $asset && -f $asset.sha256 ]] || die "missing asset or SHA-256 sidecar: $name"
    line=$(cat -- "$asset.sha256")
    line=${line%$'\r'}
    expected=${line:0:64}
    [[ $expected =~ ^[0-9A-Fa-f]{64}$ && ( ${line:64} == "  $name" || ${line:64} == " *$name" ) ]] ||
        die "invalid SHA-256 sidecar for $name"
    actual=$(sha256sum < "$asset")
    [[ ${actual%% *} == "${expected,,}" ]] || die "SHA-256 mismatch for $name"
    printf 'SHA-256 OK: %s\n' "$name" >&2
    printf '%s\n' "$asset"
}

unpack_zip() {
    local archive=$1 member=$2 entry count=0
    if command -v python3 >/dev/null; then
        python3 - "$archive" "$member" "$stage/payload" <<'PY'
import pathlib, re, shutil, sys, zipfile

archive, member, destination = sys.argv[1:]
path = pathlib.Path(destination)
with zipfile.ZipFile(archive) as zipped:
    count = 0
    for entry in zipped.infolist():
        name = entry.filename
        if member and name != member or not member and name == "scans/":
            continue
        if not member and (not re.fullmatch(r'scans/[^/\\:*?"<>|\[\]\x00-\x1f\x7f]+\.pdf', name) or '..' in name):
            raise SystemExit(f"Unsafe member in scans ZIP: {name}")
        if not entry.file_size:
            raise SystemExit(f"Empty ZIP member: {name}")
        with zipped.open(entry) as source, (path / name).open("xb") as output:
            shutil.copyfileobj(source, output)
        count += 1
    if count == 0:
        raise SystemExit(f"Required files missing from {archive}")
PY
        return
    fi

    LC_ALL=C.UTF-8 unzip -Z1 "$archive" > "$stage/zip-entries"
    while IFS= read -r entry; do
        if [[ -n $member ]]; then
            [[ $entry == "$member" ]] || continue
        else
            [[ $entry == scans/ ]] && continue
            local name=${entry#scans/}
            [[ $entry == scans/* && $name == *.pdf && ! $name =~ [[:cntrl:]] ]] || die "unsafe scans ZIP member: $entry"
            case $name in
                */*|*\\*|*..*|*:*|*\"*|*'<'*|*'>'*|*'|'*|*'?'*|*'*'*|*'['*|*']'*) die "unsafe scans ZIP member: $entry" ;;
            esac
        fi
        [[ ! -e $stage/payload/$entry ]] || die "duplicate ZIP member: $entry"
        # Stream the selected member as bytes, leaving ZIP paths and symlinks unextracted.
        LC_ALL=C.UTF-8 unzip -p "$archive" "$entry" > "$stage/payload/$entry"
        [[ -s $stage/payload/$entry ]] || die "empty ZIP member: $entry"
        ((count+=1))
    done < "$stage/zip-entries"
    ((count > 0)) || die "required files missing from $archive"
}

program=$(verified_asset "hongqi-archive-$version-linux-x64.tar.gz" "$version")
database=$(verified_asset "hongqi-archive-db-$data_version.zip" "$data_version")
tar -xOzf "$program" --occurrence=1 -- redflag > "$stage/payload/redflag"
[[ -s $stage/payload/redflag ]] || die 'Release is missing the redflag executable'
chmod 755 "$stage/payload/redflag"
unpack_zip "$database" redflag.sqlite3
files=(redflag redflag.sqlite3)
if ((with_scans)); then
    scans=$(verified_asset "hongqi-archive-scans-$data_version.zip" "$data_version")
    unpack_zip "$scans" ''
    for file in "$stage/payload/scans/"*.pdf; do files+=("scans/${file##*/}"); done
fi

if ((!no_self_test)); then
    REDFLAG_DATABASE="$stage/payload/redflag.sqlite3" "$stage/payload/redflag" search '全民国家' --json > "$stage/self-test.json"
    grep -Eq '"total"[[:space:]]*:[[:space:]]*[1-9][0-9]*' "$stage/self-test.json" ||
        die 'redflag search self-test found no articles'
    printf 'Search self-test OK\n'
fi

[[ ! -L $install_dir && ( ! -e $install_dir || -d $install_dir ) ]] || die "not an ordinary directory: $install_dir"
for suffix in -wal -shm -journal; do
    [[ ! -e $install_dir/redflag.sqlite3$suffix && ! -L $install_dir/redflag.sqlite3$suffix ]] ||
        die 'The installed database has an active journal. Close its clients before upgrading.'
done
if ((with_scans)); then
    [[ ! -L $install_dir/scans && ( ! -e $install_dir/scans || -d $install_dir/scans ) ]] || die 'scans/ must be an ordinary directory'
fi
for relative in "${files[@]}"; do
    target="$install_dir/$relative"
    [[ ! -L $target && ( ! -e $target || -f $target ) ]] || die "not an ordinary file: $target"
done
mkdir -p -- "$install_dir"
if ((with_scans)); then mkdir -p -- "$install_dir/scans"; fi
for relative in "${files[@]}"; do
    target="$install_dir/$relative"
    backup="$stage/backup/${#changes[@]}"
    changes+=("$relative")
    if [[ -e $target ]]; then mv -T -- "$target" "$backup"; fi
    mv -T -- "$stage/payload/$relative" "$target"
done
committed=1

binary="$install_dir/redflag"
link="$HOME/.local/bin/redflag"
if [[ ! -e $link && ! -L $link ]]; then
    if ! mkdir -p -- "$(dirname -- "$link")" || ! ln -s -- "$binary" "$link"; then
        printf 'Could not create %s. Use %s directly.\n' "$link" "$binary" >&2
    fi
elif [[ ! -L $link || $(readlink -- "$link") != "$binary" ]]; then
    printf 'Keeping existing %s. Use %s directly.\n' "$link" "$binary" >&2
fi

configure_mcp() {
    local escaped=$binary
    escaped=${escaped//\\/\\\\}
    escaped=${escaped//\"/\\\"}
    if ! command -v python3 >/dev/null; then
        printf 'JSON (Antigravity / Claude Desktop / Cursor):\n{"mcpServers":{"redflag":{"command":"%s","args":["mcp"]}}}\n' "$escaped"
        printf 'Codex (TOML):\n[mcp_servers.redflag]\ncommand = "%s"\nargs = ["mcp"]\n' "$escaped"
        return
    fi
    python3 - "$binary" <<'PY'
import codecs, json, os, pathlib, re, stat, sys, tempfile, uuid
try:
    import tomllib
except ImportError:
    tomllib = None

binary = sys.argv[1]
entry = {"command": binary, "args": ["mcp"]}
command = json.dumps(binary, ensure_ascii=False)
table = f'[mcp_servers.redflag]\ncommand = {command}\nargs = ["mcp"]\n'
home = pathlib.Path.home()
config_home = pathlib.Path(os.environ.get("XDG_CONFIG_HOME") or home / ".config")
paths = (
    home / ".gemini/config/mcp_config.json",
    home / ".cursor/mcp.json",
    config_home / "Claude/claude_desktop_config.json",
    config_home / "claude/claude_desktop_config.json",
    pathlib.Path(os.environ.get("CODEX_HOME") or home / ".codex") / "config.toml",
)

def unique_object(fields):
    result = dict(fields)
    if len(fields) != len(result):
        raise ValueError("duplicate JSON object keys")
    return result

decoder = json.JSONDecoder(object_pairs_hook=unique_object)
whitespace = re.compile(r"\s*")

def members(text, start):
    if text[start:start + 1] != "{":
        raise ValueError("expected a JSON object")
    result = {}
    index = whitespace.match(text, start + 1).end()
    while text[index] != "}":
        key, index = decoder.raw_decode(text, index)
        begin = whitespace.match(text, whitespace.match(text, index).end() + 1).end()
        _, end = decoder.raw_decode(text, begin)
        result[key] = (begin, end)
        index = whitespace.match(text, end).end()
        if text[index] == ",":
            index = whitespace.match(text, index + 1).end()
    return result, index

def upsert(text, start, name, value):
    fields, close = members(text, start)
    encoded = json.dumps(value, ensure_ascii=False)
    if name in fields:
        first, last = fields[name]
        return text[:first] + encoded + text[last:]
    separator = "," if fields else ""
    return text[:close] + f'{separator}\n  "{name}": {encoded}\n' + text[close:]

def merge_json(text):
    data = decoder.decode(text)
    if not isinstance(data, dict):
        raise ValueError("expected a JSON object")
    root = whitespace.match(text).end()
    fields, _ = members(text, root)
    if "mcpServers" not in fields:
        return upsert(text, root, "mcpServers", {"redflag": entry})
    start = fields["mcpServers"][0]
    servers, _ = members(text, start)
    if "redflag" not in servers:
        return upsert(text, start, "redflag", entry)
    current = data["mcpServers"]["redflag"]
    if not isinstance(current, dict):
        raise ValueError("existing redflag entry is not an object")
    start = servers["redflag"][0]
    for key, value in entry.items():
        if current.get(key) != value:
            text = upsert(text, start, key, value)
    decoder.decode(text)
    return text

def merge_toml(text):
    if tomllib is None:
        raise ValueError("TOML merging needs Python 3.11 or newer")
    data = tomllib.loads(text)
    servers = data.setdefault("mcp_servers", {})
    current = servers.get("redflag")
    if current is None:
        updated = text + "\n\n" + table
        servers["redflag"] = entry
    else:
        if not isinstance(current, dict) or "url" in current:
            raise ValueError("existing Codex redflag transport requires manual merge")
        header = re.search(r"""(?m)^[ \t]*\[[ \t]*["']?mcp_servers["']?[ \t]*\.[ \t]*["']?redflag["']?[ \t]*\][ \t]*(?:#[^\r\n]*)?(?:\r?\n|$)""", text)
        if header is None:
            raise ValueError("complex Codex redflag declaration requires manual merge")
        start = header.end()
        following = re.compile(r"(?m)^[ \t]*\[\[?[^\]\r\n]+\]\]?[ \t]*(?:#[^\r\n]*)?\r?$").search(text, start)
        end = following.start() if following else len(text)
        section = text[start:end]
        for key, value in entry.items():
            if current.get(key) == value:
                continue
            declaration = rf"""(?m)^[ \t]*["']?{key}["']?[ \t]*=[ \t]*"""
            literal = r"""(?:"(?:\\.|[^"\\\r\n])*"|'[^'\r\n]*')""" if key == "command" else r"\[[^\]\r\n]*\]"
            match = re.search(declaration + rf"(?P<value>{literal})(?=[ \t]*(?:#[^\r\n]*)?\r?$)", section)
            encoded = json.dumps(value, ensure_ascii=False)
            if match:
                first, last = match.span("value")
                section = section[:first] + encoded + section[last:]
            elif key in current or re.search(declaration, section):
                raise ValueError(f"complex Codex redflag {key} requires manual merge")
            else:
                section += f"\n{key} = {encoded}\n"
            current[key] = value
        separator = "" if header.group().endswith("\n") else "\n"
        updated = text[:start] + separator + section + text[end:]
    if tomllib.loads(updated) != data:
        raise ValueError("TOML merge changed settings outside the redflag command")
    return updated

def write_config(path, old, new):
    mode = stat.S_IMODE(path.stat().st_mode)
    backup = path.with_name(path.name + ".bak")
    if backup.exists() or backup.is_symlink():
        backup = path.with_name(f"{path.name}.{uuid.uuid4().hex}.bak")
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False, suffix=".part") as handle:
        temporary = pathlib.Path(handle.name)
        try:
            handle.write(new)
            handle.close()
            temporary.chmod(mode)
            if path.read_bytes() != old:
                raise ValueError("configuration changed during install")
            fd = os.open(backup, os.O_WRONLY | os.O_CREAT | os.O_EXCL, mode)
            with os.fdopen(fd, "wb") as file:
                file.write(old)
            os.replace(temporary, path)
        finally:
            if temporary.exists():
                temporary.unlink()
    print(f"Configured {path} (backup: {backup})")

found = manual = False
for path in paths:
    if not path.is_file():
        continue
    found = True
    try:
        if path.is_symlink():
            raise ValueError("configuration is a symbolic link")
        old = path.read_bytes()
        encoding = "utf-8-sig" if old.startswith(codecs.BOM_UTF8) else "utf-8"
        text = old.decode(encoding)
        updated = merge_toml(text) if path.suffix == ".toml" else merge_json(text)
        if text != updated:
            write_config(path, old, updated.encode(encoding))
    except (OSError, ValueError, TypeError, AttributeError) as error:
        print(f"Could not merge {path}: {error}", file=sys.stderr)
        manual = True
if not found or manual:
    print("JSON (Antigravity / Claude Desktop / Cursor):")
    print(json.dumps({"mcpServers": {"redflag": entry}}, ensure_ascii=False, indent=2))
    print("Codex (TOML):")
    print(table, end="")
PY
}

if ((!skip_config)); then
    configure_mcp
fi

printf 'Installed hongqi-archive %s at %s\n' "$version" "$install_dir"
printf 'Run: %q\n' "$binary"
