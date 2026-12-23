#!/usr/bin/env python3
"""Lists the plugins here that are not newer than Sunbird's registry offers.

An installed plugin only updates to a newer version, so whoever has Sunbird's
build of such a plugin would never get the one from here.
"""

import json
import re
import sys
import urllib.request
from pathlib import Path

ORIGINS = ("https://plugins.sunbird.tools", "https://sunbird-tools.github.io/plugins")
VERSION = re.compile(r'^ *version: *"([^"]+)"', re.MULTILINE)


def order(version):
    """The precedence of a semantic version, as a key to sort by."""
    core, _, pre = version.partition("+")[0].partition("-")
    parts = [(0, int(part), "") if part.isdigit() else (1, 0, part) for part in pre.split(".") if pre]
    return [int(part) for part in core.split(".")], not pre, parts


def registry():
    problem = None
    for origin in ORIGINS:
        request = urllib.request.Request(f"{origin}/index.json", headers={"User-Agent": "plugin-versions"})
        try:
            with urllib.request.urlopen(request, timeout=30) as answer:
                return json.load(answer)["plugins"]
        except (OSError, ValueError, KeyError) as error:
            problem = error
    sys.exit(f"could not read the registry: {problem}")


def main():
    theirs = {}
    for plugin in registry():
        name, version = plugin["name"], plugin["version"]
        theirs[name] = max(theirs.get(name, version), version, key=order)
    stale = False
    root = Path(__file__).resolve().parent.parent / "plugins"
    for name, version in sorted(theirs.items()):
        source = root / name / "src" / "lib.rs"
        ours = VERSION.search(source.read_text(encoding="utf-8")) if source.is_file() else None
        if ours and order(ours[1]) <= order(version):
            print(f"{name}: {ours[1]} here is not newer than Sunbird's {version}")
            stale = True
    sys.exit(stale)


if __name__ == "__main__":
    main()
