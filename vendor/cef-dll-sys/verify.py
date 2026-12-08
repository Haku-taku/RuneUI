#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Verify the original package and replay the recorded local patches offline."""

import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import tarfile
import tempfile


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def files(directory):
    return {path.relative_to(directory).as_posix(): digest(path)
            for path in directory.rglob("*") if path.is_file()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--work-dir", type=Path, required=True)
    arguments = parser.parse_args()
    vendor = Path(__file__).resolve().parent
    provenance = json.loads((vendor / "provenance.json").read_text())
    require(digest(arguments.archive) == provenance["archive"]["sha256"],
            "original crate archive checksum mismatch")
    series = (vendor / "patches/series").read_text().splitlines()
    require(series == [patch["file"] for patch in provenance["patches"]],
            "patch series differs from provenance")
    arguments.work_dir.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="cef-vendor-", dir=arguments.work_dir))
    with tarfile.open(arguments.archive) as archive:
        archive.extractall(work, filter="data")
    original = work / provenance["archive"]["directory"]
    require(files(original) == provenance["original_files"], "original file hashes differ")
    for patch in provenance["patches"]:
        path = vendor / "patches" / patch["file"]
        require(digest(path) == patch["sha256"], f"patch checksum mismatch: {path}")
        subprocess.run(["patch", "--batch", "--fuzz=0", "-p1", "-i", str(path)],
                       cwd=original, check=True, stdout=subprocess.PIPE, text=True)
    metadata = {"README.ui.md", "provenance.json", "verify.py"}
    actual = {name: checksum for name, checksum in files(vendor).items()
              if name not in metadata and not name.startswith("patches/")}
    expected = files(original)
    require(actual == expected,
            "replayed payload differs: " + ", ".join(sorted(
                name for name in actual.keys() | expected.keys()
                if actual.get(name) != expected.get(name))))
    for item in provenance["supplemental_sources"]:
        path = vendor / item["file"]
        require(digest(path) == item["sha256"], f"source checksum mismatch: {path}")
        if "git_blob_sha1" in item:
            contents = path.read_bytes()
            blob = b"blob " + str(len(contents)).encode() + b"\0" + contents
            require(hashlib.sha1(blob).hexdigest() == item["git_blob_sha1"],
                    f"upstream Git blob mismatch: {path}")
    print(f"PASS original archive, licenses, patch replay and {len(actual)} payload files; work: {work}")


if __name__ == "__main__":
    main()
