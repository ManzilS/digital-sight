"""Copies the license texts of everything that is built into the programs into one folder, for a download that contains them.

    python eye/tools/collect_licenses.py OUT eye hand --web cue/web

Rust: every package in the dependency tree for Windows. Web: every package that package-lock.json does not mark as for development.
Ends with an error if a package has a license that does not fit an MIT download.
"""
from __future__ import annotations

import argparse
import json
import pathlib
import re
import shutil
import subprocess

TEXTS = re.compile(r"^(licen[sc]e|copying|notice|copyright|unlicense)", re.I)
COPYLEFT = re.compile(r"\b(A?GPL|LGPL|SSPL)", re.I)


def take(out: pathlib.Path, name: str, version: str, license_: str, folder: pathlib.Path) -> tuple[str, str, str, int]:
    texts = [f for f in folder.iterdir() if f.is_file() and TEXTS.match(f.name)] if folder.is_dir() else []
    if texts:
        to = out / re.sub(r"[^\w.-]", "_", f"{name}-{version}")
        to.mkdir(parents=True, exist_ok=True)
        for f in texts:
            shutil.copyfile(f, to / f.name)
    return name, version, license_, len(texts)


def only_copyleft(license_: str) -> bool:
    """True if none of the choices ("A OR B") is free of a copyleft license."""
    return all(COPYLEFT.search(part) for part in re.split(r"\s+OR\s+|/", license_)) if license_ else False


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("out", type=pathlib.Path)
    ap.add_argument("rust", nargs="*", type=pathlib.Path)
    ap.add_argument("--web", type=pathlib.Path)
    args = ap.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    rows = set()
    for ws in args.rust:
        meta = json.loads(subprocess.run(["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", "x86_64-pc-windows-msvc"],
                                         cwd=ws, capture_output=True, check=True).stdout)
        for p in meta["packages"]:
            if p["source"]:  # ours have none
                rows.add(take(args.out, p["name"], p["version"], p["license"] or "see its files", pathlib.Path(p["manifest_path"]).parent))
    if args.web:
        for path, p in json.loads((args.web / "package-lock.json").read_text(encoding="utf-8"))["packages"].items():
            if path and not p.get("dev"):
                rows.add(take(args.out, path.split("node_modules/")[-1], p["version"], p.get("license", "see its files"), args.web / path))
    lines = [f"{n} {v}: {lic}{'' if k else '  (no license file in the package)'}" for n, v, lic, k in sorted(rows)]
    (args.out / "LIST.txt").write_text("\n".join(lines) + "\n", encoding="utf-8")
    bad = [line for line, r in zip(lines, sorted(rows)) if only_copyleft(r[2])]
    print(f"{len(rows)} packages, {sum(not r[3] for r in rows)} without a license file")
    if bad:
        raise SystemExit("license does not fit: " + "; ".join(bad))


if __name__ == "__main__":
    main()
