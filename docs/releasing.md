# Releasing Stampede

## Cutting a Release

Every user-visible change on main carries a changeset in `.changeset/`. Successful Checks on main start Release. A manual Release also requires successful Checks on the same commit. Only one Release runs at a time.

Pushes that change only `site/` or its workflow publish the website and start neither Checks nor a Release.

1. **Prepare** checks for changesets and trusted keys. On the checked revision, `./release` folds the notes into `CHANGELOG.md`, bumps the minor version if any changeset is minor or the patch version otherwise, commits and tags. CI verifies the tag, changelog and keys and saves a Git bundle as `release-commit`. Nothing has been pushed yet.
2. **Build** produces Host archives on Linux and macOS (x86_64 and aarch64) and Windows (x86_64). macOS and Windows also build Stampede Work installers and native verifiers. In parallel, **Rollback** on Linux and macOS builds a Host with throwaway keys and checks that it restores itself after a broken Update.
3. **Assemble** creates the manifest and installer scripts. **Sign** runs separately from build code, signs the archives, Work installers, verifiers and manifest with `STAMPEDE_SIGNING_KEY`, then verifies the signatures and checksums.
4. **Gate** checks the signed candidate on every platform. It tests the Work installers where available, installs the previous Release and Updates with a Terminal open. Both Gate and Rollback install real programs and services. Run them only on disposable computers.
5. **Publish** waits for Gate and Rollback. It pushes main and the tag atomically and creates the GitHub Release. If main advanced during the build, a clean merge preserves newer changesets for the next run. The tag still points to exactly what was built. A conflict stops the push.

Re-run failed jobs to retry the same candidate, including a failure after the atomic push. If main needs a fix, push the fix and let Checks run again. To start over manually, run Checks on main from the Actions tab. Pushing a tag by hand starts no workflow.

No workflow deletes or replaces a Release or its files. Hosts and the installer fetch them from `releases/download/v<version>/<file>` and `releases/latest/download/<file>`.

## Microsoft Store

On Windows, Build also packs Stampede Work as `stampede-work-x86_64-windows.msix` in the `store-package` artifact. The Store signs what it distributes, so the package is unsigned and is not a Release file. Its version is the Release's with the major raised by one (0.14.2 ships as 1.14.2.0), because the Store refuses a version that starts with 0. An app installed from the Store leaves its updates to the Store.

### First submission

1. Match the name, publisher, publisher display name and reserved display name in `app/msix/AppxManifest.xml` to Product identity in Partner Center.
2. Run **Windows** with **Build, install and upload the Microsoft Store package**, or push the candidate to a `ci/windows/msix*` ref. CI signs a disposable copy for installation, activation, upgrade and removal. Download the original unsigned MSIX from **store-package**. Run the desktop checklist on Windows 11 24H2 x64 or later.
3. Complete the first submission in Partner Center. Upload the MSIX, add screenshots, a public privacy policy, support contact, age rating, pricing and markets. Declare live generative AI. Start the description with the dependencies and costs. Suggested opening follows.

   > Stampede Work uses generative AI through separately installed agents. You need an agent and access to its model provider. Accounts, subscriptions or usage charges may apply. The local app opens in your browser. Chrome is recommended and installing the web app is optional.

4. Explain `runFullTrust` in the certification notes. Stampede runs a per-user desktop Host and tray, serves the client on loopback, opens a browser and runs user-selected command-line agents against local files. It starts at sign-in through Windows Startup Apps. Include reproducible steps and reviewer access to any required services. Show reviewers **Settings → General → Report content** in the MSIX. Users can report responses to their AI provider or [contact the Stampede developer](https://davidaflood.com/contact). Review incoming reports, address issues in Stampede and direct model-specific concerns to the provider.

### Automating updates

After first certification, associate an Entra tenant in Partner Center, add an application with submission permissions and create its key. Use the numeric seller ID and the product's Store ID, distinct from the package name. Configure GitHub using interactive prompts.

```sh
gh variable set STORE_PRODUCT_ID
gh secret set STORE_TENANT_ID
gh secret set STORE_CLIENT_ID
gh secret set STORE_CLIENT_SECRET
gh secret set STORE_SELLER_ID
```

Only when ready for automatic submissions, set `STORE_SUBMIT_ENABLED` to `true`. After a successful Windows Release, **Store** submits its MSIX for certification. The job stops if the first submission is unpublished or another submission is pending. Avoid editing Partner Center during the job. Rotate the key before expiry and remove the enable variable to pause submissions.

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
4. From a clean clone at the checked commit, download both artifacts from the same run. Verify the base and Release commit against Prepare, inspect the version bump, then sign with the recovery key using `minisign` and publish. Substitute the run ID and version below.

   ```sh
   run=RUN_ID
   tag=vVERSION
   gh run download "$run" -n unsigned -D unsigned
   gh run download "$run" -n release-commit -D prepared
   git fetch prepared/release.bundle "refs/tags/$tag:refs/tags/$tag"
   git show --stat "$tag"
   git diff HEAD "$tag"
   ```

   ```sh
   STAMPEDE_SIGNING_KEY="$(cat recovery.key)" scripts/release_sign unsigned
   scripts/release_push prepared/release.bundle "$tag" "$(git rev-parse HEAD)" "$(git rev-parse "$tag^{commit}")" &&
     gh release create "$tag" unsigned/* --verify-tag --latest --title "Stampede ${tag#v}" --notes-file NOTES
   ```

5. When you trust CI again, store the old recovery key as `STAMPEDE_SIGNING_KEY`.

Every installed Host already trusts the recovery key, so none is stranded. Other than for a leak, never remove a key the newest Release was signed with while Hosts may still be behind it.

## Stored formats

A Release must keep reading everything every earlier Release wrote. It must not rewrite stored data into a form its predecessor cannot read until it has started successfully once, because a failed Update restores the previous program over the same data.

## Dropping an old holder protocol

Raise `OLDEST` in `crates/stampede/src/protocol.rs` (Terminals) or `crates/stampede/src/chats/protocol.rs` (Chats). Hosts whose holders speak an older protocol are then warned that the Update ends their Terminals and Chats.
