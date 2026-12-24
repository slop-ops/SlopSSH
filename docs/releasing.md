# Releasing

Tags `vX.Y.Z` run `.github/workflows/release.yml`, which creates a **draft**
prerelease. Nothing is published as stable by a build.

## Before tagging

`python3 scripts/check-versions.py vX.Y.Z` compares the tag with Cargo,
`Cargo.lock`, `tauri.conf.json`, `package.json`, `package-lock.json` and the Arch
recipe. CI runs it too.

## What a draft contains

The DEB, AppImage, Arch, NSIS and MSI packages, `dependency-inventory.json`,
`SHA256SUMS` and, when signing is configured, `SHA256SUMS.asc`. A draft without
both signatures is titled **beta**.

## Signing

Signing steps run only when the matching secret exists. The project ships no keys.

| Kind | Name | Purpose |
|---|---|---|
| Secret | `WINDOWS_CERTIFICATE` | Base64 of the Authenticode `.pfx` |
| Secret | `WINDOWS_CERTIFICATE_PASSWORD` | Its password |
| Variable | `WINDOWS_TIMESTAMP_URL` | RFC 3161 timestamp server of the certificate issuer |
| Secret | `RELEASE_GPG_PRIVATE_KEY` | ASCII-armoured key that signs `SHA256SUMS` |
| Secret | `RELEASE_GPG_PASSPHRASE` | Its passphrase |
| Variable | `RELEASE_GPG_PUBLIC_KEY` | Matching public key, also published for users |

Certificates that live only in a hardware token or cloud HSM cannot be exported
as `.pfx` and need a different signing step.

## Publishing a beta

Unsigned builds are titled **beta** and stay drafts, visible to maintainers only.
Install the packages from the draft, then edit the release in GitHub, keep
**Set as a pre-release** ticked and publish it. Do not tick **latest**: the app
announces only the latest stable release, so users of 0.5.2 are not told about a
beta, and beta testers are not told about the next one.

Every release needs a new number, also after a beta: 0.6.0, then 0.6.1. Windows
installers accept no `-beta` suffix, and the same number twice looks like no
update.

CI builds all packages on every push to `main`, so check that it passed before
tagging. The notes of a release are its section in `CHANGELOG.md`.

## Promoting

After testing the draft, run the **Promote release** workflow with its tag. It
publishes those same files as stable only if the advisory checks pass, both
installers carry a valid Authenticode signature, the GPG signature and checksums
verify and the package set is complete. Add required reviewers to the
`stable-release` environment to control who can promote. Editing a draft by hand
in GitHub bypasses these checks.

## Verifying a download

Put every file of the release in one folder, get the public key from a source you
trust and run:

```sh
python3 scripts/verify-release.py DOWNLOADS --version X.Y.Z --public-key release-key.asc
```

To check a single package, use `gpg --verify SHA256SUMS.asc SHA256SUMS` and then
`sha256sum --ignore-missing -c SHA256SUMS`.

## Dependencies

`cargo deny --all-features check` reads `deny.toml`. Licences, bans and sources
run on every build. Advisories run in `audit.yml`, which does not stop test
builds but does stop promotion. To accept an advisory, add it to
`advisories.ignore` with a reason.

The app only tells users that a newer version exists. It downloads nothing.
