#!/usr/bin/env python3
"""Prepare release artifacts. Never tag, upload, or publish."""
import argparse
import hashlib
import json
import os
import re
import subprocess
import tarfile
import tempfile
import tomllib
from pathlib import Path


def run(*args, **kwargs):
    output = subprocess.check_output(args, text=True, **kwargs)
    if args[0] == "cargo" and args[1] != "metadata":
        print(output, end="", flush=True)
    return output


def release_notes(manifest, changelog, version):
    if not re.fullmatch(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-(?:alpha|beta|rc)\.(0|[1-9][0-9]*))?", version):
        raise ValueError("Expected X.Y.Z or X.Y.Z-alpha.N/beta.N/rc.N")
    if manifest["package"]["version"] != version:
        raise ValueError("Version must match Cargo.toml")
    heading = f"## [{version}]"
    if changelog.splitlines().count(heading) != 1:
        raise ValueError("Add exactly one changelog heading: " + heading)
    notes = changelog.split(heading + "\n", 1)[1].split("\n## [", 1)[0].strip()
    if not notes or notes == "TODO":
        raise ValueError("Release notes must describe shipped behavior and limits")
    return notes + "\n"


def validate(version):
    manifest = tomllib.loads(Path("Cargo.toml").read_text())
    notes = release_notes(manifest, Path("CHANGELOG.md").read_text(), version)
    if run("git", "status", "--porcelain").strip():
        raise ValueError("Release preparation requires a clean checkout")
    sdk = manifest.get("dependencies", {}).get("applecider", {})
    if not re.fullmatch(r"[0-9a-f]{40}", sdk.get("rev", "")):
        raise ValueError("Client release requires an exact Applecider commit pin")
    return manifest, notes


def compiler_flags(env):
    if "CARGO_ENCODED_RUSTFLAGS" in env:
        return env["CARGO_ENCODED_RUSTFLAGS"].split("\x1f") if env["CARGO_ENCODED_RUSTFLAGS"] else []
    if "RUSTFLAGS" in env:
        return env["RUSTFLAGS"].split()
    configured = any(key == "CARGO_BUILD_RUSTFLAGS" or
                     key.startswith("CARGO_TARGET_") and key.endswith("_RUSTFLAGS") for key in env)
    cargo_home = Path(env.get("CARGO_HOME", Path.home() / ".cargo"))
    directories = [path / ".cargo" for path in [Path.cwd(), *Path.cwd().parents]] + [cargo_home]
    def has_flags(value):
        return isinstance(value, dict) and any(key == "rustflags" or has_flags(item) for key, item in value.items())
    for directory in dict.fromkeys(directories):
        for filename in ("config", "config.toml"):
            path = directory / filename
            if path.is_file():
                try:
                    config = tomllib.loads(path.read_text())
                except (OSError, UnicodeError, tomllib.TOMLDecodeError) as error:
                    raise ValueError("Cannot inspect Cargo compiler configuration") from error
                configured |= has_flags(config) or "include" in config
    if configured:
        raise ValueError("Configured Cargo rustflags require explicit RUSTFLAGS or CARGO_ENCODED_RUSTFLAGS for release preparation")
    return []


def build_environment(scratch):
    env = dict(os.environ)
    flags = compiler_flags(env)
    home = Path.home()
    roots = [(home, "/src/home"),
             (Path(env.get("CARGO_HOME", home / ".cargo")), "/src/cargo"),
             (Path(env.get("RUSTUP_HOME", home / ".rustup")), "/src/rustup"),
             (Path.cwd(), "/src/kili"), (scratch, "/src/build")]
    for root, destination in roots:
        for source in dict.fromkeys((root.absolute(), root.resolve())):
            flags.append(f"--remap-path-prefix={source}={destination}")
    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(flags)
    return env


def neutral_owner(member):
    member.uid = member.gid = 0
    member.uname = member.gname = ""
    # PAX ownership fields would override the neutral header on extraction.
    member.pax_headers = {key: value for key, value in member.pax_headers.items()
                          if key not in ("uid", "gid", "uname", "gname")}
    return member


def build_artifacts(package, version, output, scratch):
    metadata = json.loads(run("cargo", "metadata", "--locked", "--no-deps", "--format-version=1"))
    targets = next(p for p in metadata["packages"] if p["name"] == package)["targets"]
    binaries = [t["name"] for t in targets if "bin" in t["kind"]]
    if not binaries:
        raise ValueError("No client binaries found")
    run("cargo", "build", "--locked", "--release", "--bins", "--target", "x86_64-unknown-linux-gnu", "--target-dir", str(scratch / "target"), env=build_environment(scratch))
    with tarfile.open(output / f"{package}-{version}-x86_64-unknown-linux-gnu.tar.gz", "w:gz") as stream:
        for binary in binaries:
            stream.add(scratch / "target/x86_64-unknown-linux-gnu/release" / binary, arcname=binary, filter=neutral_owner)
    source = scratch / "source.tar"
    run("git", "archive", "--format=tar", f"--prefix={package}-{version}/", "-o", str(source), "HEAD")
    with tarfile.open(source) as original:
        headers = {key: value for key, value in original.pax_headers.items()
                   if key not in ("uid", "gid", "uname", "gname")}
        with tarfile.open(output / f"{package}-{version}-source.tar.gz", "w:gz", pax_headers=headers) as stream:
            for member in original:
                stream.addfile(neutral_owner(member), original.extractfile(member) if member.isfile() else None)


def prepare(version, output):
    manifest, notes = validate(version)
    toolchain = run("rustc", "-Vv").strip()
    host = next((line[6:] for line in toolchain.splitlines() if line.startswith("host: ")), "")
    if host != "x86_64-unknown-linux-gnu":
        raise ValueError("Client artifacts require host x86_64-unknown-linux-gnu")
    compiler_flags(dict(os.environ))
    if output.exists():
        raise ValueError("Output directory must not exist")
    package = manifest["package"]["name"]
    sha = run("git", "rev-parse", "HEAD").strip()
    identity = dict(package=package, version=version, commit=sha,
                    sdk_commit=manifest["dependencies"]["applecider"]["rev"],
                    lock_sha256=hashlib.sha256(Path("Cargo.lock").read_bytes()).hexdigest(),
                    toolchain=toolchain, target=host)
    output.mkdir(parents=True)
    (output / "release.json").write_text(json.dumps(identity, indent=2) + "\n")
    (output / "notes.md").write_text(notes)
    with tempfile.TemporaryDirectory(prefix="release-build-") as scratch:
        build_artifacts(package, version, output, Path(scratch))
    files = sorted(output.iterdir())
    (output / "SHA256SUMS").write_text("".join(hashlib.sha256(p.read_bytes()).hexdigest() + "  " + p.name + "\n" for p in files))
    print(json.dumps(identity))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("output", type=Path, nargs="?")
    parser.add_argument("--check", action="store_true", help="Validate metadata without building or writing")
    args = parser.parse_args()
    if args.check == (args.output is not None):
        parser.error("Supply either --check or an output directory")
    try:
        if args.check:
            validate(args.version)
        else:
            prepare(args.version, args.output.resolve())
    except (ValueError, subprocess.CalledProcessError) as error:
        if isinstance(error, subprocess.CalledProcessError) and error.output:
            print(error.output, end="")
        parser.exit(1, str(error) + "\n")
