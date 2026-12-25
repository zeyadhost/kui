# Pinned X11 and GNU Emacs sources

`scripts/build-emacs-gui.sh` downloads every archive into the fixed canonical staging root `/tmp/kui-x11-build/work`, verifies the SHA-256 below before extraction, and builds static x86-64 v1 musl artifacts with `-mno-avx`, no PIE, and no upstream source patches. The fixed root is deliberate: autotools and the Emacs portable dumper otherwise record the clone-specific absolute build path. Runtime data uses the logical `/usr/local` prefix through a sysrooted compiler wrapper, so artifacts contain the deterministic canonical build path only where upstream records build-time source locations, never the checkout path. Final distributable artifacts are copied back under untracked `build/`. Emacs is configured `--with-x --with-x-toolkit=lucid` with the optional subsystems listed in the script disabled. The portable dump is loaded through kui's fixed file-backed mmap support.

| Archive | SHA-256 | License file in upstream archive |
|---|---|---|
| emacs-30.1.tar.gz | 54404782ea5de37e8fcc4391fa9d4a41359a4ba9689b541f6bc97dd1ac283f6c | `COPYING` (GPL-3.0-or-later) |
| libX11-1.8.12.tar.xz | fa026f9bb0124f4d6c808f9aef4057aad65e7b35d8ff43951cef0abe06bb9a9a | `COPYING` (MIT/X11) |
| libxcb-1.17.0.tar.xz | 599ebf9996710fea71622e6e184f3a8ad5b43d0e5fa8c4e407123c88a59a6d55 | `COPYING` (MIT/X11) |
| xcb-proto-1.17.0.tar.xz | 2c1bacd2110f4799f74de6ebb714b94cf6f80fb112316b1219480fd22562148c | `COPYING` (MIT/X11) |
| xorgproto-2024.1.tar.xz | 372225fd40815b8423547f5d890c5debc72e88b91088fbfb13158c20495ccb59 | `COPYING-*` (MIT/X11) |
| libXau-1.0.12.tar.xz | 74d0e4dfa3d39ad8939e99bda37f5967aba528211076828464d2777d477fc0fb | `COPYING` (MIT/X11) |
| libXdmcp-1.1.5.tar.xz | d8a5222828c3adab70adf69a5583f1d32eb5ece04304f7f8392b6a353aa2228c | `COPYING` (MIT/X11) |
| libXext-1.3.6.tar.xz | edb59fa23994e405fdc5b400afdf5820ae6160b94f35e3dc3da4457a16e89753 | `COPYING` (MIT/X11) |
| libICE-1.1.2.tar.xz | 974e4ed414225eb3c716985df9709f4da8d22a67a2890066bc6dfc89ad298625 | `COPYING` (MIT/X11) |
| libSM-1.2.6.tar.xz | be7c0abdb15cbfd29ac62573c1c82e877f9d4047ad15321e7ea97d1e43d835be | `COPYING` (MIT/X11) |
| libXt-1.3.1.tar.xz | e0a774b33324f4d4c05b199ea45050f87206586d81655f8bef4dba434d931288 | `COPYING` (MIT/X11) |
| libXmu-1.2.1.tar.xz | fcb27793248a39e5fcc5b9c4aec40cc0734b3ca76aac3d7d1c264e7f7e14e8b2 | `COPYING` (MIT/X11) |
| libXpm-3.5.17.tar.xz | 64b31f81019e7d388c822b0b28af8d51c4622b83f1f0cb6fa3fc95e271226e43 | `COPYING` (MIT/X11) |
| libXaw-1.0.16.tar.xz | 731d572b54c708f81e197a6afa8016918e2e06dfd3025e066ca642a5b8c39c8f | `COPYING` (MIT/X11) |
| xtrans-1.6.0.tar.xz | faafea166bf2451a173d9d593352940ec6404145c5d1da5c213423ce4d359e92 | `COPYING` (MIT/X11) |
| ncurses-6.5.tar.gz | 136d91bc269a9a5785e5f9e980bc76ab57428f604ce3e5a5a90cebc767971cc6 | `COPYING` (X11-like ncurses license) |
| pkgconf-2.3.0.tar.xz | 3a9080ac51d03615e7c1910a0a2a8df08424892b5f13b0628a204d3fcce0ea8b | `COPYING` (ISC) |

The optional libXpm `sxpm` demonstration utility is not built because it hard-requires host `xgettext`; its library, headers, and pkg-config file are built from the unmodified pinned archive. This is a build-target selection, not a source patch.

The X server's embedded 8x16 font is generated from kui's existing VGA font (`userspace/x11font.h`), and its color table is generated from the MIT-licensed X11 `rgb.txt` database (`userspace/x11colors.h`). Upstream license texts are copied into the ISO under `userspace-source/x11-licenses/` by `scripts/build-iso.sh`.
