"""Verify the standalone installers embed the manifest's data release tag."""

import json
from pathlib import Path
import re


ROOT = Path(__file__).resolve().parent.parent
TAG = re.compile(r"v[0-9]+\.[0-9]+\.[0-9]+(?:[-.][0-9A-Za-z.-]+)?")


def main():
    manifest = json.loads((ROOT / "data-manifest.json").read_text(encoding="utf-8"))
    data_tag = manifest.get("data_tag")
    if not isinstance(data_tag, str) or not TAG.fullmatch(data_tag):
        raise SystemExit("data-manifest.json: invalid data_tag")

    for filename, declaration in (
        ("install.ps1", r"^\$defaultDataTag[ \t]*=[ \t]*'([^'\n]*)'[ \t]*$"),
        ("install.sh", r"^default_data_tag='([^'\n]*)'[ \t]*$"),
    ):
        script = (ROOT / filename).read_text(encoding="utf-8-sig")
        defaults = re.findall(declaration, script, re.MULTILINE)
        if defaults != [data_tag]:
            raise SystemExit(f"{filename}: expected one default data tag {data_tag}, found {defaults}")
    print(f"Installer data tags match data-manifest.json: {data_tag}")


if __name__ == "__main__":
    main()
