# Arch Linux and AUR packaging

CI builds an x86_64 Arch package from the checked-out source in an Arch Linux container. The job installs the package in that container and checks the desktop entry and shared libraries. Pull requests and pushes to main upload it as the `arch-artifacts` workflow artifact. A tagged build includes it in the draft GitHub release alongside the Debian, AppImage, MSI, and NSIS packages.

## Install the GitHub release package

Download the `slopssh-<version>-1-x86_64.pkg.tar.zst` file from the GitHub release or extract it from the `arch-artifacts` workflow download. Install the package with pacman on an up-to-date Arch Linux system.

```bash
version='<downloaded version>'
sudo pacman -U "./slopssh-$version-1-x86_64.pkg.tar.zst"
```

Set `version` to the version shown in the downloaded filename. Launch **SlopSSH** from the application menu or run `slopssh`.

## Publish a source package to the AUR

Use `slopssh` for the source build once you have confirmed the name is available. A recipe that downloads a CI-built binary would use the name `slopssh-bin`. See the official requirements for your account, SSH key, package name, and first submission. [AUR submission guidelines](https://wiki.archlinux.org/title/AUR_submission_guidelines)

1. Publish a GitHub tag whose **public** source archive contains `packaging/arch/slopssh.desktop`. Tags created before the Arch packaging files landed cannot build this package.
2. Create an AUR account and register its SSH key. Clone the AUR recipe repository using your account.
3. Download the exact archive from the tag URL that the recipe will use. Generate the recipe and its SHA-256 from those bytes.

   ```bash
   version='<published version>'
   archive="slopssh-$version.tar.gz"
   curl --fail --location "https://github.com/slop-ops/SlopSSH/archive/refs/tags/v$version.tar.gz" --output "$archive"
   git clone ssh://aur@aur.archlinux.org/slopssh.git aur-slopssh
   python3 scripts/prepare-arch-package.py "$archive" aur-slopssh
   ```

4. Add your AUR maintainer name and email as a comment at the top of the generated `PKGBUILD`. Install Arch's `base-devel` and `namcap` packages, then build the recipe as a regular user, check the package, and regenerate its metadata.

   ```bash
   cd aur-slopssh
   makepkg --syncdeps
   namcap PKGBUILD "slopssh-$version-1-x86_64.pkg.tar.zst"
   makepkg --printsrcinfo > .SRCINFO
   ```

   Review any namcap findings and launch the installed package before publishing. See the [package linting guide](https://wiki.archlinux.org/title/Namcap).

5. Commit and push `PKGBUILD` and `.SRCINFO` to the AUR repository. Keep source archives and compiled packages out of that repository.

   ```bash
   git add PKGBUILD .SRCINFO
   git commit -m "Package SlopSSH $version"
   git push origin HEAD:master
   ```

For a new upstream version, repeat the archive, checksum, metadata, and test steps. For a packaging-only update, keep `pkgver` and increment `pkgrel` in the AUR recipe before regenerating `.SRCINFO`. See the [Arch packaging guidelines](https://wiki.archlinux.org/title/Arch_package_guidelines).

The GitHub workflow builds the Arch package and attaches it to the draft release. AUR publication uses the separate AUR Git repository and remains a maintainer step.
