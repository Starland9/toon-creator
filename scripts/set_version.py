#!/usr/bin/env python3
"""Writes one version number everywhere the app declares it.

Usage: python3 scripts/set_version.py 0.2.0

Files: Cargo.toml ([workspace.package] version), app/src-tauri/tauri.conf.json, app/package.json.
The release pipeline calls it with the computed tag version before building; run it yourself
to move the base (e.g. 0.2.0 or 1.0.0): the pipeline then publishes 0.2.0, 0.2.1, 0.2.2, ...
Only the version lines change: the rest of each file keeps its formatting.
"""

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
SEMVER = re.compile(r"^\d+\.\d+\.\d+$")


def replace_once(path: pathlib.Path, pattern: str, version: str) -> None:
    text = path.read_text(encoding="utf-8")
    new, count = re.subn(pattern, lambda m: f"{m.group(1)}{version}{m.group(2)}", text, count=1,
                         flags=re.MULTILINE)
    if count != 1:
        sys.exit(f"set_version: no version found in {path.relative_to(ROOT)}")
    path.write_text(new, encoding="utf-8")
    print(f"{path.relative_to(ROOT)} -> {version}")


def main() -> None:
    if len(sys.argv) != 2 or not SEMVER.match(sys.argv[1]):
        sys.exit("usage: python3 scripts/set_version.py MAJOR.MINOR.PATCH (e.g. 0.2.0)")
    version = sys.argv[1]
    # Cargo.toml: the first `version = "..."` after [workspace.package].
    cargo = ROOT / "Cargo.toml"
    text = cargo.read_text(encoding="utf-8")
    start = text.find("[workspace.package]")
    if start < 0:
        sys.exit("set_version: [workspace.package] not found in Cargo.toml")
    head, tail = text[:start], text[start:]
    tail, count = re.subn(r'^(version\s*=\s*")[^"]*(")', lambda m: f"{m.group(1)}{version}{m.group(2)}",
                          tail, count=1, flags=re.MULTILINE)
    if count != 1:
        sys.exit("set_version: no version in [workspace.package] of Cargo.toml")
    cargo.write_text(head + tail, encoding="utf-8")
    print(f"Cargo.toml -> {version}")
    replace_once(ROOT / "app/src-tauri/tauri.conf.json", r'^(\s*"version":\s*")[^"]*(")', version)
    replace_once(ROOT / "app/package.json", r'^(\s*"version":\s*")[^"]*(")', version)


if __name__ == "__main__":
    main()
