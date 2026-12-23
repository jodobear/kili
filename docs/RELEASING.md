# Releases

Follow [shared process](https://github.com/jodobear/rustic-applesauce/blob/master/docs/RELEASING.md).

- Independent version; exact SDK pin + lockfile.
- **Release candidate**: VERSION on reviewed commit. Metadata check precedes CI/build.
- Artifacts: Linux x86-64 GNU binaries, source, identity, notes, checksums. Built on Ubuntu 24.04; other targets unsupported.
- **Publish release**: VERSION + candidate run ID. Requires protected `release` environment, enable variable, matching annotated tag. GitHub assets only; no registry token.

Local, clean checkout, Python 3.12+, Rust 1.100.1, Linux x86-64 GNU:

```sh
python3 dev/release.py VERSION --check
python3 dev/release.py VERSION /absolute/new/output
```

The helper remaps compiler paths for the checkout, temporary build directory, home,
Cargo cache and Rust toolchain cache to `/src/` labels. Explicit global compiler flags are preserved. Without global flags, preparation
refuses target/build environment rustflags and Cargo configuration declaring
rustflags or includes, rather than silently overriding them. Supply reviewed
effective flags explicitly through `RUSTFLAGS` or `CARGO_ENCODED_RUSTFLAGS`. This
check is conservative, including target configurations that may not apply. `CARGO_ENCODED_RUSTFLAGS` takes precedence over `RUSTFLAGS`, as it
does in Cargo. Both archives use UID/GID 0 and empty user/group names. File bytes
and executable permissions are preserved. Source archives retain the global Git
commit comment. This does not promise reproducible
builds or remove private strings embedded by source code or build scripts.

Before distribution, inspect the actual extracted binary and source, tar member
names and ownership, version, SDK pin, lockfile, notes and checksums. Confirm the
path inspection rejects a deliberately contaminated private control. Rebuild and
repeat inspection after moving or changing source. These checks do not select a
license or authorize a tag, upload or release.
