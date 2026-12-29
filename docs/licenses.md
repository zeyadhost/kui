# Licenses and sources

The [MIT license](../LICENSE) covers the kui kernel and logo. Bundled works retain their own terms.

## Artwork and fonts

| Asset | Terms and provenance |
| --- | --- |
| Compact icons | [SE98 GPL-2.0](../assets/icons/se98/LICENSE), [icon sources](../assets/icons/se98/README.md) |
| Classic icons | [Papirus GPL-3.0](../assets/icons/papirus/LICENSE), [source catalog](../assets/icons/catalog.tsv) |
| Adobe Helvetica | [Adobe Systems and Digital Equipment Corporation notice](../assets/fonts/helvetica/COPYING), [X.Org sources](../assets/fonts/helvetica/source.json) |
| Inter | [SIL Open Font License 1.1](../assets/fonts/compact-ui/OFL.txt) |
| Terminus 4.49 | [SIL Open Font License 1.1](../assets/fonts/terminus/OFL.txt), [source archive](https://deb.debian.org/debian/pool/main/x/xfonts-terminus/xfonts-terminus_4.49.orig.tar.gz) |
| Wat | [Upstream](https://github.com/ChloeVPin/Wat), [MIT](../assets/Wat-LICENSE), [Shantell Sans](../assets/fonts/wat/LICENSE-ShantellSans.txt), [Geist Mono](../assets/fonts/wat/LICENSE-GeistMono.txt), [Marks](../assets/fonts/wat/LICENSE-Marks.txt) |

Compact loads SE98 icons separately at boot. The ISO includes the Helvetica notice and source record.

## Terminal and applications

The terminal uses [vte](https://github.com/alacritty/vte), arrayvec and memchr under their MIT terms. Their [notices](../assets/terminal-LICENSES) ship in the PC ISO and the Xbox media’s `artwork.zip`.

The ISO includes sources and license notices for BusyBox, musl, TinyCC, Dropbear and mg in `/userspace-source` alongside the build and SDK packaging scripts. It also carries the pinned Python build script and license notices for CPython, zlib, Expat, libmpdec, BLAKE2 and SHA-3. mg is the portable OpenBSD editor. Its notice is `/userspace-source/mg/NOTICE` on the ISO.

See the [X11 and GNU Emacs source list](x11-emacs.md) for pinned archives and their notices.

The build verifies SHA-256 hashes for the [doomgeneric source](https://github.com/ozkl/doomgeneric/tree/e257a09527062bfb986b6e5e0780839b6cbd5b71), [Chocolate Doom's GPLv2-or-later checksum module](https://github.com/chocolate-doom/chocolate-doom/commit/4ffeb43fb33f5899f1aaf2b4bae484d2a3d71211), the Debian shareware archive and the extracted Episode 1 `doom1.wad`. The ISO includes that WAD, the patched GPL engine source, build instructions and separate notices under `/usr/share/doom/`. See [the distribution notes](../assets/doom/README.txt) and [build script](../scripts/build-doom.sh). No game data is tracked in Git.

## Firmware

The probe build embeds the unmodified [Intel 8260 firmware](../assets/firmware/iwl8260/source.json) under [Intel’s firmware license](../assets/firmware/iwl8260/LICENCE.iwlwifi_firmware). The probe ISO includes the notice and metadata under `/firmware-source/iwl8260`. The normal build excludes this firmware.

The repository and ISO include the unmodified Intel Meteor Lake GuC 70.53.0 binary (320,320 bytes) under [Intel’s separate firmware license](../assets/firmware/mtl/LICENSE.i915). The build checks the [pinned SHA-256](../assets/firmware/mtl/source.json) and ships the notice and source metadata in `/firmware-source` alongside the binary in `/boot`.
