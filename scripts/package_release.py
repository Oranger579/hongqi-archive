"""Package verified release inputs into independent archives and SHA-256 files."""

import argparse
from hashlib import file_digest
from pathlib import Path
import re
import tarfile
import tempfile
import zipfile


ROOT = Path(__file__).resolve().parent.parent
TAG = re.compile(r"v[0-9]+\.[0-9]+\.[0-9]+(?:[-.][0-9A-Za-z.-]+)?")


def package(output, name, files, compression):
    for source, _ in files:
        if not source.is_file():
            raise FileNotFoundError(source)
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output) as directory:
        archive = Path(directory) / name
        if compression is None:
            with tarfile.open(archive, "w:gz") as tar:
                for source, member in files:
                    tar.add(source, arcname=member, recursive=False)
        else:
            with zipfile.ZipFile(archive, "w", compression, compresslevel=9) as zipped:
                for source, member in files:
                    zipped.write(source, arcname=member)
        with archive.open("rb") as file:
            sha = file_digest(file, "sha256").hexdigest()
        sidecar = archive.with_name(name + ".sha256")
        sidecar.write_text(f"{sha}  {name}\n", encoding="ascii", newline="\n")
        size = archive.stat().st_size
        archive.replace(output / name)
        sidecar.replace(output / sidecar.name)
    print(f"{name}\t{size}\t{sha}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--platform", choices=("windows", "linux"))
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--data", action="store_true")
    args = parser.parse_args()
    if not TAG.fullmatch(args.tag):
        parser.error("--tag must be a version tag such as v0.2.0")
    if not args.platform and not args.data:
        parser.error("select --platform, --data, or both")
    if args.platform:
        windows = args.platform == "windows"
        executable = "redflag.exe" if windows else "redflag"
        binary = args.binary or ROOT / "target" / "release" / executable
        scripts = ("install.ps1", "install.cmd") if windows else ("install.sh",)
        files = [(binary, executable)] + [(ROOT / name, name) for name in ("README.md", "LICENSE", *scripts)]
        extension = "zip" if windows else "tar.gz"
        package(args.output, f"hongqi-archive-{args.tag}-{args.platform}-x64.{extension}",
                files, zipfile.ZIP_DEFLATED if windows else None)
    if args.data:
        db = ROOT / "redflag.sqlite3"
        if any(db.with_name(db.name + suffix).exists() for suffix in ("-wal", "-shm", "-journal")):
            parser.error("finish pending SQLite activity before packaging the database")
        scans = sorted((ROOT / "scans").glob("*.pdf"))
        if not scans:
            parser.error("no PDFs found in scans/")
        package(args.output, f"hongqi-archive-db-{args.tag}.zip", [(db, db.name)], zipfile.ZIP_DEFLATED)
        package(args.output, f"hongqi-archive-scans-{args.tag}.zip",
                [(scan, f"scans/{scan.name}") for scan in scans], zipfile.ZIP_STORED)


if __name__ == "__main__":
    main()
