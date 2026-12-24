# Releasing

A release is `dcmkit` and `dcmkit-cli` on crates.io with the same version, a tag `vX.Y.Z` on the
commit `dcmkit` was published from, and a GitHub release
([ADR 0009](../decisions/0009-one-library-crate.md)). The owner publishes; Claude prepares the
release PR and never runs `cargo publish` without `--dry-run`. Publishing without a token kept
anywhere is #218.

## What cannot be undone
- **A published version.** Its files and metadata never change, and its number is never free
  again. `cargo yank` keeps new projects from picking it, and deletes nothing.
- **A name.** crates.io lets an owner delete a crate within 72 hours, or later only under
  conditions ([policy](https://crates.io/policies)).
- **A tag others have fetched.** So the tag comes after the publish: a publish that fails leaves
  none behind.

## 1. The release PR
Before the first release of a package, look in the browser whether its name is free:
<https://crates.io/crates/dcmkit> and <https://crates.io/crates/dcmkit-cli> must not show a crate.
`cargo publish --dry-run` does not check that.

The PR's last commit, `chore: release X.Y.Z`, holds everything that is true only once the release is
out:
- `Cargo.toml`: the version, in `[workspace.package]` and in `[workspace.dependencies]` (a test
  compares the two), and both lock files (`cargo update --workspace`, here and in `fuzz/`);
- `fuzz/seeds/` and `fuzz/seeds-net/`, which hold the version (`cargo xtask fuzz-seeds`);
- `CHANGELOG.md`: "Unreleased" becomes `[X.Y.Z] - <date of the publish>`, a new, empty
  "Unreleased" goes above it, and the links at the end get the new tag;
- `docs/roadmap.md`, "Where we are": the milestone's state, with the same date.

CI packs both packages and builds each from its package. The PR merges on the day of the publish,
right before it, without auto-merge: from the merge on, `main` tells its readers to install a
version that has to be there.

A newer minimum Rust version (`rust-version`) is no breaking change, but gets an entry under
"Changed" in the changelog.

## 2. Publish (PowerShell)
From a new clone, so that no local file gets into a package and line endings are those of the
repository. The account on crates.io needs a verified email address
(<https://crates.io/settings/profile>), or the upload is refused.

```powershell
$release = Join-Path $env:TEMP 'dcmkit-release'   # must not exist; see below
git clone -c core.autocrlf=false https://github.com/RobertHabrich/dcmkit $release
Set-Location $release
git log -1                                        # the release commit, its CI green
cargo publish --workspace --dry-run --locked      # uploads nothing
```

On a second attempt the directory exists, and `git clone` stops. Remove it first, so that the clone
is new (`Set-Location $env:TEMP; Remove-Item -Recurse -Force $release`), or give `$release` another
name.

docs.rs builds the API docs with a nightly toolchain, after the publish, when a failure can only be
fixed by another release. So build them that way before (`rustup toolchain install nightly`, once):

```powershell
$env:RUSTFLAGS = '--cfg docsrs'
$env:RUSTDOCFLAGS = '--cfg docsrs -D warnings'
cargo +nightly doc -p dcmkit --no-deps --all-features --locked
Remove-Item Env:RUSTFLAGS, Env:RUSTDOCFLAGS       # or the publish builds with them
```

Make an API token on <https://crates.io/settings/tokens>, with a short expiry and the right to
publish these two crates only (scope `publish-update`; for a crate's first version `publish-new`).
Then:

```powershell
cargo login                                       # asks for the token; not as an argument
cargo publish -p dcmkit --locked                  # permanent
cargo publish -p dcmkit-cli --locked              # permanent; needs dcmkit in the index
cargo logout
```

Revoke the token on the same page: `cargo logout` only removes it from this machine.

**If the second publish fails,** `dcmkit` X.Y.Z is out and stays. After a network error or a
timeout, look at crates.io first, as the upload may have arrived; if not, run the second command
again. If `dcmkit-cli` itself has to change, fix it on `main`. As long as `dcmkit` has not changed
since, `dcmkit-cli` can still be published as X.Y.Z, from the fixed commit. If `dcmkit` changed,
release both as X.Y.Z+1.

## 3. Check, in an empty directory

```powershell
$try = Join-Path $env:TEMP 'dcmkit-try'
cargo new $try
Set-Location $try
cargo add dcmkit --features tokio
cargo build
cargo install --locked dcmkit-cli --root "$try\installed"
& "$try\installed\bin\dcmkit.exe" --version
```

docs.rs builds the API docs after the upload: <https://docs.rs/dcmkit> shows the version, and the
module `services` with the feature it needs.

## 4. Tag and GitHub release

```powershell
Set-Location $release
git tag -a vX.Y.Z -m "dcmkit X.Y.Z" <commit>      # an annotated tag, as those before
git push origin vX.Y.Z
gh release create vX.Y.Z --verify-tag --title "dcmkit X.Y.Z" --notes-file <file>
```

`<commit>` is the one `dcmkit` was published from. If `dcmkit-cli` came from a later one, that commit
gets no tag, and the notes name it.

The notes sum up the release and link to its section of the changelog.
