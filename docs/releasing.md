# Releasing Stampede

## Cutting a Release

Every user-visible change on main carries a changeset in `.changeset/`. Pushing main with changesets pending releases them: `.github/workflows/checks.yml` runs `./check` on Linux (`x86_64` and `aarch64`) and the Windows suite for every push to main, and when it passes, `.github/workflows/release.yml` runs on that commit, one run at a time, and publishes only if every job passes:

1. **Pending**: stops when no changesets are pending, and, with a warning, while either trusted key is a placeholder.
2. **Cut**: `./release` folds the changesets into the version and `CHANGELOG.md`, bumping minor if any changeset is `minor` and patch otherwise, commits, and tags. The job pushes the commit and tag to main. If main has moved on, it stops, and the newer commit's run releases instead.
3. **Verify**: the tag is `v` plus the crate version, the commit is on main, `CHANGELOG.md` has that version, and neither trusted key is a placeholder. Run the same checks locally with `scripts/release_verify.py v<version>`.
4. **Build**: `scripts/release_build.py` on each platform (`x86_64` and `aarch64` on Linux and macOS, `x86_64` on Windows), without secrets. On macOS and Windows, `scripts/release_work.py` bundles the same Host binary and the Tauri app into a desktop installer, and `--work` builds a small native Release verifier.
5. **Assemble**: `release.json`, `install.sh` and `install.ps1` beside the archives; generate the Work installers' command-line scripts with the Release version, verifier checksums and trusted public keys.
6. **Sign**: `scripts/release_sign` signs the archives, Work installers, verifiers and manifest with the `STAMPEDE_SIGNING_KEY` secret, in a job that runs no build code, then verifies the signatures.
7. **Gate**: `scripts/release_gate.py` checks Work installers on macOS and Windows, including rejection of an invalid signature and the installed Host version. On each platform it installs the previous Release with `install.sh` (or `install.ps1` on Windows), Updates it to the signed candidate with a Terminal open, then checks that a `gate` build restores itself after a throwaway-signed Release that cannot start. It installs real programs and services, so run it only on disposable computers.
8. **Publish**: a GitHub Release with every file, its notes from the changelog, marked latest unless a newer Release already is.

Don't run `./release` yourself: a tag pushed by hand starts no workflow. If a job after Cut fails, the tag stays; fix the cause and re-run the failed jobs from the run's page. If Checks failed or Cut never ran, run Checks on main again from the Actions tab; Release follows when it passes.

No workflow deletes or replaces a Release or its files. Hosts, the installer and Cloud Hosts fetch them from `releases/download/v<version>/<file>` and `releases/latest/download/<file>`.

## One-time setup

Generate two keys from a checkout, in a directory outside the repository and outside `~/.config/stampede` (which `stampede uninstall --purge` deletes):

```sh
mkdir -m 700 ~/stampede-release-keys
cargo run -q --example minisign -- -G -s ~/stampede-release-keys/signing.key
cargo run -q --example minisign -- -G -s ~/stampede-release-keys/recovery.key
```

Each prints its public key. Paste them over the `SIGNING` and `RECOVERY` placeholders in `crates/stampede/src/release.rs`.

- Store the signing key as the repository secret: `gh secret set STAMPEDE_SIGNING_KEY < ~/stampede-release-keys/signing.key`.
- Move the recovery key offline and delete it from this disk.
- Enable private vulnerability reporting in the repository's security settings.

## If the signing key leaks

The recovery key signs the next Release by hand and becomes the signing key; a new recovery key replaces it.

1. `gh secret delete STAMPEDE_SIGNING_KEY`, so CI cannot sign.
2. Generate a new recovery key as above and keep it offline.
3. In `release.rs`, put the current recovery public key over `SIGNING` and the new one over `RECOVERY`, removing the leaked key. Add a changeset and push. CI cuts the Release and stops at Sign.
4. Download the unsigned files from that run, sign them with the recovery key (needs `minisign`), and publish them:

   ```sh
   gh run download <run-id> -n unsigned -D DIR
   STAMPEDE_SIGNING_KEY="$(cat recovery.key)" scripts/release_sign DIR
   gh release create v<version> DIR/* --verify-tag --latest --title "Stampede <version>" --notes-file NOTES
   ```

5. When you trust CI again, store the old recovery key as `STAMPEDE_SIGNING_KEY`.

Every installed Host already trusts the recovery key, so none is stranded. Other than for a leak, never remove a key the newest Release was signed with while Hosts may still be behind it.

## Stored formats

A Release must keep reading everything every earlier Release wrote. It must not rewrite stored data into a form its predecessor cannot read until it has started successfully once, because a failed Update restores the previous program over the same data.

## Dropping an old holder protocol

Raise `OLDEST` in `crates/stampede/src/protocol.rs` (Terminals) or `crates/stampede/src/chats/protocol.rs` (Chats). Hosts whose holders speak an older protocol are then warned that the Update ends their Terminals and Chats.
