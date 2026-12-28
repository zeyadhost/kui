# Publish a kui release

## Prepare the tag

Update the [changelog](../CHANGELOG.md), the [quick start](../README.md) and the [networked boot command](gateway.md#boot-with-networking) with the new release version and filenames. Check that the PC and Xbox builds report the intended version. Run the [release checks](testing.md#check-both-targets) before tagging the approved commit.

## Build the release files

From a clean checkout of the release tag, run `make release-assets` with Python 3, QEMU, the ISO build tools and the [Xenon toolchain](xbox360.md) installed. The build uses a private copy of the tagged source and boots the PC ISO to capture Compact. From v0.5.0, `build/release/<tag>/` contains the PC ISO, desktop PNG, captures ZIP, Xbox 360 ZIP and `SHA256SUMS`. The Xbox archive includes the matching commit ID, XeLL boot files, USB image, DVD ISO and artwork licences. The captures ZIP records the kui commit, pinned Limine revision and ISO hash. The build ignores local `KUI_*` overrides, including `KUI_BIN_DIR`. Move any previous bundle aside before rebuilding.

Run `make verify-release-assets` locally and inspect the screenshots. Both remote checks, `make verify-release-upload` and `make verify-published-release`, require GitHub CLI 2.54 or newer. Check `gh --version` and sign in to GitHub before running them.

## Verify the draft

Push the release tag and upload all staged files to a draft on `github.com/zeyadhost/kui`. Run `make verify-release-upload` immediately before publishing. The check resolves the GitHub tag to the recorded commit and checks the draft and asset IDs before and after downloading. It streams each asset through SHA-256 without writing it to disk and stops at the first byte beyond the staged size, even when the GitHub CLI omits digest metadata. Keep the draft unpublished if verification fails.

Keep one editor in charge from verification through publication. The check cannot lock the draft. A change after verification could go public when you click Publish. If anyone edits the draft or you lose track of its state, verify again before publishing.

## Check the public downloads

After publishing, run `make verify-published-release` before announcing the release. This checks the public files against the same local bundle. These maintainer checks require the build record in newly generated archives. For v0.2.1, use the checksum instructions in the [release notes](https://github.com/zeyadhost/kui/releases/tag/v0.2.1).

## Website and artwork

The [kui website](https://github.com/zeyadhost/kui-website) has its own repository. Edit the download page, boot guide and site assets there.

This repository’s [assets directory](../assets/) is the canonical source for the light and dark `kui-wordmark-*.svg` banners and their 2× PNGs. Update them here first, then copy all four files unchanged to the website.
