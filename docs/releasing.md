# Releasing

A tag `vX.Y.Z` runs `.github/workflows/release.yml`. When every test passes and all
packages are built, it **publishes** the release, and the app tells users of older
versions about it.

## Before tagging

`python3 scripts/check-versions.py vX.Y.Z` compares the tag with Cargo,
`Cargo.lock`, `tauri.conf.json`, `package.json`, `package-lock.json` and the Arch
recipe. CI runs it too. CI also builds every package on each push to `main`, so
check that it passed first. Every release needs a new plain number: Windows
installers accept no suffix such as `-beta`.

## What a release contains

The DEB, AppImage, Arch, NSIS and MSI packages, `dependency-inventory.json`,
`SHA256SUMS` and, when signing is configured, `SHA256SUMS.asc`. The notes are the
section of that version in `CHANGELOG.md`.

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
run on every build. Advisories run in `audit.yml`, every week and on `main`;
they do not stop a release. To accept an advisory, add it to
`advisories.ignore` with a reason.

The app only tells users that a newer version exists. It downloads nothing.
