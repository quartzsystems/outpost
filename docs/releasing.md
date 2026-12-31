# Releasing

A release is the git tag `v<VERSION>` and the GitHub release that carries its
packages. CI creates both; nobody tags by hand.

## Cutting a release

1. Make sure `CHANGELOG.md` has entries under `## Unreleased`.
2. Run `ci/version.sh prepare X.Y.Z`. It writes `VERSION` and adds a
   `## X.Y.Z - <today>` heading under `## Unreleased`, so the entries move into the
   new section and `Unreleased` starts empty again.
3. Review the diff, run `just check`, commit (`Release X.Y.Z`) and push to `main`.

That is all. On that push `release.yml`:

1. **gate** reads `VERSION`. If tag `vX.Y.Z` already exists, or `CHANGELOG.md` has no
   non-empty `## X.Y.Z` section, it stops there and the run is green. This is what
   happens on every ordinary push.
2. **ci** runs `ci.yml` as a reusable workflow: `just check`; the agents built and
   tested on Linux, Windows and macOS runners; the static musl build; the agents'
   manifest signed (see [The agent signing key](#the-agent-signing-key));
   `ci/package.sh`; the load test; and the install, update and uninstall test on Debian 12,
   Ubuntu 24.04 and AlmaLinux 8 and 9.
3. **publish** (the only job with `contents: write`) checks `SHA256SUMS`, signs it
   (see [Signing](#signing)), then
   creates the release through the API. The API also creates the lightweight tag
   `vX.Y.Z` on the commit that was built. Notes come from `ci/version.sh notes`. The
   assets are the `.deb`, the `.rpm`, `install.sh`, `uninstall.sh`, `SHA256SUMS`
   (which covers the other four) and its signature `SHA256SUMS.asc`. The release is marked latest, so
   `releases/latest/download/install.sh` and `uninstall.sh` serve it. See
   `docs/INSTALL.md` for what the two scripts do.

CI makes no commits and uses no personal identity. A `concurrency` group keeps two
release runs from racing.

## Dry run

Actions → Release → Run workflow, with `dry_run` checked (the default), or:

```
gh workflow run release.yml -f dry_run=true
```

A dry run builds and tests every asset whatever the gate says, signs the agents and
`SHA256SUMS` to prove the signing secrets work, and never publishes. The gate logs whether a real
run would publish. The packages can be downloaded from the run's `packages` artifact.

## Signing

`SHA256SUMS` is signed with an OpenPGP key whose public half is committed as
`src/packaging/release-signing-key.asc` (fingerprint
`83C1EE5ABDC66DCDCE73023274DA8AD67EF619CB`) and carried inline by `install.sh` and
`uninstall.sh`; `ci/package.sh` fails if an inline copy differs from the file.
`install.sh` refuses a release whose `SHA256SUMS.asc` is missing or not by that key.

The private key and its passphrase are the repository secrets `RELEASE_SIGNING_KEY`
(the ASCII-armored secret key) and `RELEASE_SIGNING_PASSPHRASE`. Only the publish
job's signing step sees them. It imports the key into a temporary keyring, signs
with the key whose fingerprint the committed public key has, deletes the keyring,
and checks the signature with `gpgv` against the committed public key. The offline
backup of the key also holds its revocation certificate.

`ci/install-test.sh` cannot use the release key: it signs its packages with a
throwaway key and runs a copy of `install.sh` that carries that key, and runs the
other cases with `OUTPOST_INSECURE_SKIP_SIGNATURE=1`, which `install.sh` accepts only
together with `OUTPOST_RELEASE_BASE`.

### Replacing the key

Installed systems hold no key; each run of `install.sh` trusts the key in that
script. Replace the key only if it is lost or exposed:

1. Make a new signing-only key, with no expiry, on a trusted machine:
   `gpg --quick-gen-key "Outpost releases (Quartz Systems)" ed25519 sign never`.
   Keep the revocation certificate gpg writes to `openpgp-revocs.d/`.
2. Export the public key armored into `src/packaging/release-signing-key.asc` and
   paste the same block into `install.sh` and `uninstall.sh` (`release_key`). Update
   the fingerprint here and in `docs/INSTALL.md`.
3. Set `RELEASE_SIGNING_KEY` (`gpg --armor --export-secret-keys FINGERPRINT`) and
   `RELEASE_SIGNING_PASSPHRASE` to the new key, then run a dry run.
4. Release, saying in the notes that the key changed and giving the new
   fingerprint. If the old key was exposed, publish its revocation certificate.

Copies of `install.sh` from older releases keep trusting the old key; an exposed old
key is a reason to tell users to fetch `install.sh` again.

## The agent signing key

Agents install only updates whose manifest is signed by this Ed25519 key. Its public
half is committed as `src/packaging/agent-signing-key.pub` and compiled into the agents
and `outpost-setup`; the private half is the repository secret `AGENT_SIGNING_KEY`. Only
the step of `ci.yml` that signs a release's manifest sees it, and that step checks the
result against the committed public key. It is never on an Outpost server, so whoever
takes over a server cannot give its devices other software.

To make it, on a trusted machine:

```
cargo run -p signing --bin agent-keygen
```

It asks for a file, writes the private key there and prints the public one. Commit the
public key as `src/packaging/agent-signing-key.pub`, set the secret from the file
(`gh secret set AGENT_SIGNING_KEY < FILE`), keep an offline backup of the file, delete
it, and run a dry run.

Every CI run that is not a release, every test, and `just package` use throwaway keys
instead, so agents from them never accept a release's update, nor the other way round.
Without the committed key a release build of the agents fails.

**Do not lose it.** Installed agents trust only the key they were built with. After a
planned change, agents of the last release signed by the old key cannot update to the
next one by themselves: they must be installed again. If the key was exposed, whoever
has it still needs to control a server (or its address and certificate) to reach a
device; replace it, release, and reinstall the agents.

## macOS

Remote desktop on Macs, the viewer for them and showing them as devices, is **off** in releases: the
agents say "Not available on macOS yet" and there is no viewer to download. Tests in CI have it on, signed
locally. macOS keeps what somebody allowed in System Settings only for a program that is
signed with a certificate, and warns about others, so it needs an Apple Developer
membership first.

To turn it on, with that membership:

1. In the Apple Developer account, under Certificates, make a **Developer ID Application**
   certificate, and a **Developer ID Installer** one (for a `.pkg`; nothing we ship is one yet, so it may wait).
   In Keychain Access export each with its private key as `.p12`, both with the same password.
2. In App Store Connect, under Users and Access, Integrations, make a team API key with the role
   **Developer**. It can be downloaded once, as `AuthKey_….p8`. Note its key ID and the issuer ID.
3. Set the repository's secrets. Each command asks for the value or reads the file; nobody else
   needs to see them:

   ```
   base64 -i application.p12 | gh secret set APPLE_DEVELOPER_ID_APPLICATION
   base64 -i installer.p12 | gh secret set APPLE_DEVELOPER_ID_INSTALLER
   gh secret set APPLE_CERTIFICATE_PASSWORD
   gh secret set APPLE_API_KEY < AuthKey_XXXXXXXXXX.p8
   gh secret set APPLE_API_KEY_ID
   gh secret set APPLE_API_ISSUER_ID
   ```

   Keep offline backups of the files and delete them.
4. Turn the switch on: `gh variable set OUTPOST_MACOS_SESSIONS --body 1`.
5. Run a [dry run](#dry-run). Its `packages` artifact has the disk image and the agents. On a Mac that has
   never seen them, check that `spctl -a -vv -t open --context context:primary-signature` accepts the disk image, that
   the viewer opens without a warning, and hold a session in both directions. Go through
   "What only a real Mac shows" in `docs/R3.md`.
6. Release as usual. Update the first paragraph of "Remote desktop on macOS" in `docs/INSTALL.md`.

Only the step of `ci.yml` that builds a release's agents on macOS sees these secrets.
`ci/apple.sh` takes the certificates into a keychain that is deleted after it, signs the agents before they go into
`outpost-setup`, the bundle and the disk image, all with the hardened runtime, has Apple notarize them, and staples the
disk image. Without the secrets it signs locally and notarizes nothing, and the build goes on; with the
switch on and no certificate it fails, so an unsigned viewer is never released.

`com.apple.developer.persistent-content-capture` would spare people the question that macOS 15 asks about once a
month. Apple gives that entitlement on request, to programs for remote desktop. Ask for it once the
membership is there (it needs a provisioning profile, for which the helper would have to become a bundle);
nothing here depends on it.

## If something fails

- **Nothing published, run red.** Fix the problem on `main` and push. The gate sees
  that the version is still untagged and tries again.
- **Bad release published.** Do not delete or move the tag. Cut the next patch
  version with the fix. Tags are never rewritten.

## Versions

`VERSION` is the only place the product version is written. The crates stay at
`0.1.0` and `src/web/app/package.json` at `0.0.0`; the binary, `outpost --version`,
the OpenAPI document and the packages all take the version from `VERSION` at build
time.
