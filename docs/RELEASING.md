# Releases

Follow the [shared release process](https://github.com/jodobear/rustic-applesauce/blob/master/docs/RELEASING.md).
Kili versions independently; retain its exact SDK pin and lockfile.

## Prepare locally

Requires a clean checkout, Python 3.12+, Rust 1.100.1 and Linux x86-64 GNU.

```sh
python3 dev/release.py VERSION --check
python3 dev/release.py VERSION /absolute/new/output
```

Metadata check precedes builds. Outputs: binary, source, identity, notes and
checksums. Candidates use Ubuntu 24.04; other targets unsupported.

| Packaging rule | Behavior |
|---|---|
| Paths | Checkout, build, home, Cargo and toolchain paths remapped under `/src/` |
| Explicit flags | `CARGO_ENCODED_RUSTFLAGS` overrides `RUSTFLAGS`; preserve effective flags |
| No global flags | Refuse target/build env rustflags and Cargo config rustflags/includes; supply reviewed effective flags explicitly |
| Archives | UID/GID 0, empty owner names; preserve bytes, executable permissions and source Git comment |
| Limits | No reproducible-build guarantee; embedded source/build-script strings may remain |

Flag refusal is conservative, including configurations inactive for this target.

## Inspect and publish

Before distribution:

- Inspect extracted binary/source, tar names/ownership, version, pin, lock,
  notes and checksums.
- Confirm path checks reject a deliberately contaminated control.
- Rebuild and reinspect after changing or moving source.

Publishing requires VERSION, candidate run ID, protected `release` environment,
enable variable and matching annotated tag. GitHub assets only; no registry token.
Preparation and inspection do not authorize a tag, upload or release.
