"""The one release version of the crate, the wheel and the npm package, read from every file that carries it.

The version is `[workspace.package] version` in rust/Cargo.toml. Every workspace crate inherits it, the wheel takes it from the Python binding's crate (pyproject.toml declares the version dynamic), and the npm manifest and the lock file repeat it, so they are checked against it. sendforth writes them all when it releases.

Usage:
  release-version.py get            prints the version, after checking every file agrees with it
  release-version.py check          the same check, printing nothing on success

Exits 1, naming each file, when they disagree, and 2 for bad usage.
"""

from __future__ import annotations

import json
import re
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WORKSPACE_MANIFEST = ROOT / "rust" / "Cargo.toml"
LOCK = ROOT / "rust" / "Cargo.lock"
SCHEMA = ROOT / "schemas" / "crossmap.schema.json"
# The published npm package's manifest. The repository root's package.json holds only the release tooling and no version: sendforth reads the last release from the tags.
NPM_MANIFEST = ROOT / "packages" / "crossmap" / "package.json"

# A workspace dependency on a published sibling crate, whose exact requirement carries the release version: `crossmap = { path = "crates/crossmap", version = "=1.2.3" ... }`.
SIBLING_REQUIREMENT = re.compile(r'(?m)^(crossmap(?:-cli)? = \{ path = "crates/[^"]+", version = "=)([^"]+)(")')


def workspace_version() -> str:
    """The version `[workspace.package]` declares."""
    version = tomllib.loads(WORKSPACE_MANIFEST.read_text())["workspace"]["package"]["version"]
    if not isinstance(version, str):
        message = f"{WORKSPACE_MANIFEST}: [workspace.package] version is not a string"
        raise TypeError(message)
    return version


def workspace_members() -> set[str]:
    """The package names of the workspace's members, which are the lock file's entries without a `source`."""
    members = tomllib.loads(WORKSPACE_MANIFEST.read_text())["workspace"]["members"]
    names = set()
    for member in members:
        manifest = tomllib.loads((WORKSPACE_MANIFEST.parent / member / "Cargo.toml").read_text())
        names.add(manifest["package"]["name"])
    return names


def locked_member_versions() -> dict[str, str]:
    """The version the lock file records for each workspace member."""
    members = workspace_members()
    return {package["name"]: package["version"] for package in tomllib.loads(LOCK.read_text())["package"] if "source" not in package and package["name"] in members}


CANONICAL_SCHEMA_ID = "https://raw.githubusercontent.com/ExaDev/crossmap/main/schemas/crossmap.schema.json"


def schema_id() -> str | None:
    """The `$id` declared by the committed schema, if present."""
    found = json.loads(SCHEMA.read_text()).get("$id")
    return found if isinstance(found, str) else None


def disagreements(version: str) -> list[str]:
    """Every file that carries a version other than `version`, each with what it carries."""
    problems = []
    requirements = SIBLING_REQUIREMENT.findall(WORKSPACE_MANIFEST.read_text())
    if not requirements:
        problems.append(f"{WORKSPACE_MANIFEST.relative_to(ROOT)}: no sibling crate requirement found")
    problems.extend(f"{WORKSPACE_MANIFEST.relative_to(ROOT)}: requirement ={found} on a sibling crate" for _, found, _ in requirements if found != version)
    found_npm = json.loads(NPM_MANIFEST.read_text())["version"]
    if found_npm != version:
        problems.append(f"{NPM_MANIFEST.relative_to(ROOT)}: version {found_npm}")
    for name, found in sorted(locked_member_versions().items()):
        if found != version:
            problems.append(f"{LOCK.relative_to(ROOT)}: {name} {found}")
    missing = workspace_members() - locked_member_versions().keys()
    problems.extend(f"{LOCK.relative_to(ROOT)}: no entry for {name}" for name in sorted(missing))
    found_schema = schema_id()
    if found_schema != CANONICAL_SCHEMA_ID:
        problems.append(f"{SCHEMA.relative_to(ROOT)}: $id is {found_schema!r}, expected {CANONICAL_SCHEMA_ID!r}")
    return problems


def main(arguments: list[str]) -> int:
    """Runs the command line; returns the exit status."""
    match arguments:
        case ["get" | "check" as command]:
            version = workspace_version()
            problems = disagreements(version)
            for problem in problems:
                print(f"{problem}, and rust/Cargo.toml has {version}", file=sys.stderr)
            if problems:
                return 1
            if command == "get":
                print(version)
            return 0
        case _:
            print(__doc__, file=sys.stderr)
            return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
