"""Build the local neo3 crate and check its default unit and integration tests."""

import argparse
from collections import Counter
import json
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[1]


def fresh_source(member: tarfile.TarInfo, destination: str) -> tarfile.TarInfo:
    # Cargo normalizes archive timestamps. Preserving them can cause a previous
    # version's test executable to look newer than an updated source file.
    if not member.isfile():
        raise ValueError(f"Expected a regular file in the crate: {member.name}")
    return tarfile.data_filter(member, destination).replace(mtime=None)


def list_tests(command: list[str]) -> Counter[str]:
    output = subprocess.check_output([*command, "--", "--list"], cwd=ROOT, text=True)
    tests = Counter(
        line.removesuffix(": test") for line in output.splitlines() if line.endswith(": test")
    )
    if not tests:
        raise SystemExit("Cargo listed no tests")
    return tests


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--allow-dirty", action="store_true",
                        help="Include uncommitted changes when packaging")
    parser.add_argument("--offline", action="store_true", help="Use cached Cargo dependencies")
    parser.add_argument("--config", action="append", default=[], help="Pass a config override to Cargo")
    args = parser.parse_args()
    cargo = ["cargo"]
    for config in args.config:
        cargo.extend(["--config", config])
    if args.offline:
        cargo.append("--offline")
    metadata = json.loads(subprocess.check_output(
        [*cargo, "metadata", "--format-version", "1", "--no-deps", "--locked"], cwd=ROOT
    ))
    package = next(p for p in metadata["packages"] if p["name"] == "neo3")
    target = Path(metadata["target_directory"])
    name = f"neo3-{package['version']}"
    pack = [*cargo, "package", "--locked", "-p", "neo3", "--no-verify"]
    if args.allow_dirty:
        pack.append("--allow-dirty")
    subprocess.run(pack, cwd=ROOT, check=True)

    test = [*cargo, "test", "--locked", "-p", "neo3", "--lib", "--tests"]
    expected = list_tests(test)
    with tempfile.TemporaryDirectory(prefix="neo3-crate-") as temp:
        with tarfile.open(target / "package" / f"{name}.crate", "r:gz") as archive:
            archive.extractall(temp, filter=fresh_source)
        # Prevent Cargo from joining an unrelated workspace above the system
        # temp directory. Keep the extracted manifest and lockfile untouched.
        workspace = Path(temp)
        (workspace / "Cargo.toml").write_text(
            f'[workspace]\nmembers = ["{name}"]\nresolver = "2"\n', encoding="utf-8"
        )
        shutil.copyfile(workspace / name / "Cargo.lock", workspace / "Cargo.lock")
        # Keep the packaged build cache separate from the worktree. Running
        # Cargo from ROOT also retains the project's toolchain configuration.
        packaged = [*test, "--manifest-path", str(workspace / "Cargo.toml"),
                    "--target-dir", str(target / "packaged-sdk")]
        actual = list_tests(packaged)
        if expected != actual:
            missing = sorted((expected - actual).elements())
            extra = sorted((actual - expected).elements())
            raise SystemExit(f"Test inventories differ. Missing {missing}. Extra {extra}.")
        print(f"Matched {expected.total()} tests in {name}.crate", flush=True)
        subprocess.run([*packaged, "--no-fail-fast"], cwd=ROOT, check=True)


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as error:
        raise SystemExit(error.returncode) from None
