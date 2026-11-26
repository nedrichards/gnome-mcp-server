# Systemd system extension packaging

## First target

Build for Fedora 45 Silverblue on native x86_64 and aarch64 runners. The
available host is Fedora 45, while the development Toolbx is Fedora 44.
Use a digest-pinned Fedora 45 build root for the release binary so its linked
GLib/GIO and other system libraries match the host. Preserve the Ubuntu build
jobs. Debian can use the same packaging design with its own build root,
metadata and validation.
[Fedora Silverblue filesystem layout](https://raw.githubusercontent.com/fedora-silverblue/silverblue-docs/master/modules/ROOT/pages/technical-information.adoc)

## Image and verification

1. Stage `/usr/bin/gnome-mcp-server` as root-owned and executable. Put the MIT
   license, documentation and an inert example allowlist under `/usr/share`.
   Keep services, active config, accounts, D-Bus policy, keyrings and copies of
   system libraries outside the image.
2. Add `/usr/lib/extension-release.d/extension-release.gnome-mcp-server` to
   `gnome-mcp-server.raw`. Use `ID=fedora`, `VERSION_ID=45`,
   `ARCHITECTURE=x86-64` or `arm64`, `SYSEXT_SCOPE=system`,
   `SYSEXT_ID=gnome-mcp-server` and the package version as
   `SYSEXT_VERSION_ID`. Retain the raw filename inside a versioned,
   OS- and architecture-specific archive.
   [Extension metadata](https://www.freedesktop.org/software/systemd/man/latest/os-release.html)
3. Exercise a staged directory in a disposable VM, then generate a signed
   GPT/EROFS image with dm-verity using `systemd-repart --make-ddi=sysext`.
   Use disposable keys in PR validation and protected release signing.
   Publish checksums and provenance with each image. Require independent
   signature verification in the install instructions because the stock
   host policy can accept unsigned images.
   [Image builder](https://www.freedesktop.org/software/systemd/man/latest/systemd-repart.html) ·
   [Image policy](https://www.freedesktop.org/software/systemd/man/latest/systemd.image-policy.html)

## Installation, rollback and acceptance

- After verification, replace the stable image atomically in root-owned
  `/var/lib/extensions` and keep the previous version outside discovery.
  Run `systemd-sysext refresh`, inspect status, and restart the MCP client.
  To roll back, restore the previous image or move this image out of discovery
  and refresh. Recheck the image after an OSTree rebase or rollback because
  `/var` is shared across deployments.
  [Systemd sysext](https://www.freedesktop.org/software/systemd/man/latest/systemd-sysext.html)
- Have the logged-in GNOME client launch `/usr/bin/gnome-mcp-server` over
  stdio as the desktop user. Use a trusted launch directory and an explicit
  tool allowlist. The extension makes the executable available through the
  host filesystem. Confirm host launching separately for Flatpak clients.
- Require VM checks on both architectures for payload, ELF and ABI, matching
  metadata and signature, rejection of tampered and mismatched images,
  enforcing SELinux, non-root legacy and modern stdio, and removal. Validate
  read-only power status in a real Silverblue GNOME Wayland session before
  publication.
