# Releasing

A release is `dcmkit` and `dcmkit-cli` on crates.io with the same version, an annotated tag
`vX.Y.Z` on the commit they were published from, and a GitHub release with the `dcmkit` command
built for five targets ([ADR 0009](../decisions/0009-one-library-crate.md)). The workflow
[`release.yml`](../../.github/workflows/release.yml) does all of it. No token is stored anywhere.

**Only the owner approves the deployment to the environment `release`.** Claude acts with the
owner's GitHub account, so GitHub cannot tell the two apart, and this rule is what separates them:
Claude never approves a deployment, and starts a real release only when the owner asks for that
release. Claude never runs `cargo publish` without `--dry-run`.

## What cannot be undone
- **A published version.** Its files and metadata never change, and its number is never free
  again. `cargo yank` keeps new projects from picking it, and deletes nothing.
- **A name.** crates.io lets an owner delete a crate within 72 hours, or later only under
  conditions ([policy](https://crates.io/policies)).
- **A tag others have fetched.** So the tag comes after the publish: a publish that fails leaves
  none behind.
- **A GitHub release.** Releases are immutable here: once one is public, its files and its tag
  cannot change. It can be deleted, but its tag name cannot be used again.
- **An attestation.** The record that a file was built by a run is public. It is made only after the
  approval.

## 1. The release PR
The PR's last commit, `chore: release X.Y.Z`, holds everything that is true only once the release is
out:
- `Cargo.toml`: the version, in `[workspace.package]` and in `[workspace.dependencies]` (a test
  compares the two), and both lock files (`cargo update --workspace`, here and in `fuzz/`);
- `fuzz/seeds/` and `fuzz/seeds-net/`, which hold the version (`cargo xtask fuzz-seeds`);
- `CHANGELOG.md`: "Unreleased" becomes `[X.Y.Z] - <date of the publish>`, a new, empty
  "Unreleased" goes above it, and the links at the end get the new tag;
- `docs/releases/X.Y.Z.md`: the text of the GitHub release, as the owner approved it. It sums up the
  release and links to its section of the changelog, with absolute links;
- `docs/roadmap.md`, "Where we are": the milestone's state, with the same date.

A newer minimum Rust version (`rust-version`) is no breaking change, but gets an entry under
"Changed" in the changelog. A newer toolchain (`rust-toolchain.toml`) may bring another version of
musl: `xtask/licenses/musl-COPYRIGHT` then has to be that version's.

The change of the lock file runs the build of the release on the PR. The PR merges on the day of
the publish, right before it, without auto-merge: from the merge on, `main` tells its readers to
install a version that has to be there. Nothing else merges until the release is out: the workflow
releases the newest commit of `main`, and refuses one with entries under "Unreleased".

## 2. Rehearsal
Once CI of the merged commit on `main` is green:

```sh
gh workflow run release.yml --ref main
```

This is the default, a rehearsal: it builds, runs and packs everything and publishes nothing. What
would stop a real release is a warning of the job `plan`. The archives are the artifact
`release-files` of the run, to look into or try.

## 3. Release

```sh
gh workflow run release.yml --ref main -f rehearsal=false
```

or on GitHub: Actions > Release > Run workflow, with the switch "Rehearsal" off. The workflow:
1. checks that the commit can be released (`plan`): it is on `main`, its required checks are green,
   the changelog has the section and the release its notes, the tag does not exist;
2. builds the five archives, each on a runner of its target, and runs the command of each; builds
   both packages as crates.io gets them, and the API docs as docs.rs does;
3. **waits for the owner**, who approves on the page of the run ("Review deployments"), after a look
   at its summary. Rejecting leaves nothing behind;
4. attests the files, publishes `dcmkit`, then `dcmkit-cli`;
5. tags the commit, and publishes the GitHub release with the archives and `SHA256SUMS`.

## When a step fails
- **Before the approval:** nothing is out. Fix it on `main`, and start again. A job that got no
  runner or lost its network: "Re-run failed jobs".
- **After it:** "Re-run failed jobs", which asks for the approval again if `publish` failed. The
  run keeps its commit and its files. A crate that is on crates.io is passed over if it is from
  this commit, and so are the tag and the release.
- **`dcmkit` is out and `dcmkit-cli` itself has to change:** the workflow refuses to publish the two
  from different commits. Release both as X.Y.Z+1.
- **The tag cannot be made** (GitHub may refuse the workflow a tag on a commit when workflow files
  have changed on `main` since): the owner makes it, and runs the failed job again.

  ```sh
  git tag -a vX.Y.Z -m "dcmkit X.Y.Z" <commit of the run>
  git push origin vX.Y.Z
  ```

A re-run is possible for 30 days. Later, or if crates.io does not accept the workflow, publish and
release by hand, below.

## 4. Check, in an empty directory (PowerShell)

```powershell
$try = Join-Path $env:TEMP 'dcmkit-try'
cargo new $try
Set-Location $try
cargo add dcmkit --features tokio
cargo build
cargo install --locked dcmkit-cli --root "$try\installed"
& "$try\installed\bin\dcmkit.exe" --version

gh release download vX.Y.Z -R RobertHabrich/dcmkit --dir files
Get-ChildItem files | ForEach-Object {
    gh attestation verify $_ -R RobertHabrich/dcmkit `
        --signer-workflow RobertHabrich/dcmkit/.github/workflows/release.yml `
        --source-ref refs/heads/main
}
Expand-Archive files\dcmkit-X.Y.Z-x86_64-pc-windows-msvc.zip .
& .\dcmkit-X.Y.Z-x86_64-pc-windows-msvc\dcmkit.exe --version
```

docs.rs builds the API docs after the upload: <https://docs.rs/dcmkit> shows the version, and the
module `services` with the feature it needs.

## By hand
The fallback, for when the workflow cannot finish; the owner does it.

### The crates
From a new clone, so that no local file gets into a package and line endings are those of the
repository. In PowerShell:

```powershell
$release = Join-Path $env:TEMP 'dcmkit-release'   # must not exist: remove an old one first
git clone -c core.autocrlf=false https://github.com/RobertHabrich/dcmkit $release
Set-Location $release
git checkout <commit>                             # the release commit, its CI green
cargo publish --workspace --dry-run --locked      # uploads nothing
```

Make an API token on <https://crates.io/settings/tokens>, with a short expiry and only the scope
`publish-update` for these two crates. (A new crate's first version needs `publish-new`, and cannot
come from the workflow.) Then:

```powershell
cargo login                                       # asks for the token; not as an argument
cargo publish -p dcmkit --locked                  # permanent
cargo publish -p dcmkit-cli --locked              # permanent; needs dcmkit in the index
cargo logout
```

Leave out what is out already: after a network error or a timeout, look at crates.io first, as the
upload may have arrived. Revoke the token on the same page: `cargo logout` only removes it from this
machine. Then re-run the failed jobs of the workflow, which find both crates from their commit, and
tag and release, even if crates.io still refuses the workflow a token.

### The tag and the GitHub release
When no run can be re-run any more. The files are those of the run that built the release, which
GitHub keeps for 90 days. In the clone, on the commit of that run (Git Bash; compare the content of
`SHA256SUMS` with the summary on the page of the run):

```sh
gh run download <run id> -R RobertHabrich/dcmkit --name release-files --dir ../release-files
(cd ../release-files && sha256sum --check --strict SHA256SUMS)
git tag -a vX.Y.Z -m "dcmkit X.Y.Z" <commit>
git push origin vX.Y.Z
gh release create vX.Y.Z -R RobertHabrich/dcmkit --verify-tag --title "dcmkit X.Y.Z" \
  --notes-file docs/releases/X.Y.Z.md ../release-files/*
```

Leave out the tag if it is there, on that commit. All files go into the one command, as nothing can
be added to a published release.

Only the job `publish` attests files. If it got as far as the step "Attest where the files were
built", they have their attestation, and it stays valid. If not, files released this way have none,
nothing can make up for it later, and `gh attestation verify` fails for them: say so in the notes.

## Setup (one-time)
- **crates.io**, for each of the two crates (its page > Settings > Trusted Publishing > Add):
  GitHub, repository owner `RobertHabrich`, repository name `dcmkit`, workflow filename
  `release.yml`, environment `release`. Both are needed: the token of a run covers the crates set
  up. Leave publishing with API tokens allowed, or the way by hand is closed.
- **Environment `release`** (repository Settings > Environments): required reviewer: the owner;
  deployment branches: `main` only; administrators cannot bypass the rules. "Prevent self-review"
  stays off, as the owner's account also starts the run. It must exist before the first release:
  GitHub makes a missing environment on its own, without any protection.
- **Immutable releases** (repository Settings > General > Releases): on.
