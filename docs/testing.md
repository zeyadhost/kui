# Test a checkout

Start in the repository root with the [build dependencies](build.md). Use disposable home images and test credentials. Keep personal disks and provider keys out of test runs.

## Run the main checks

```sh
make check
make check-desktop
```

The first command runs host tests and builds the kernel. The desktop suite boots QEMU and exercises the clock, Start menu, OpenUI windows, permission prompts, Pulse, Files and viewers. Install QEMU and ImageMagick for those checks.

To repeat just the Pulse test after `make iso`, run `python3 scripts/check-pulse.py`. For all desktop examples, use `make check-examples` and inspect `build/examples/`.

## Pick a focused check

| Target | Coverage | Additional requirements |
| --- | --- | --- |
| `make check-boot` | BIOS and UEFI boot from read-only USB | OVMF |
| `make check-kernel` | Single and multiple CPUs | Use `KUI_TCG=1` for software emulation |
| `make check-shell`, `make check-unix`, `make check-python` | Terminal, Unix tools and Python | ImageMagick |
| `make check-ssh` | Host keys, remote commands and file transfer | OpenSSH including legacy SCP |
| `make check-home`, `make check-install` | Storage and local packages | Disposable test images |
| `make check-fat` | Whole disks and partitions | dosfstools, mtools and sfdisk |
| `make check-x11`, `make check-emacs-gui` | X11 clients and graphical GNU Emacs | PC ISO |
| `make check-hardware` | Emulated display, sound, input and network | QEMU |
| `make check-gpu` | Accelerated display and 3D | [Hardware rendering](hardware.md#qemu-graphics) |
| `make check-print` | Receipt rendering and submission | Local IPP fixture |

## Test Gateway and providers

Install Python’s `cryptography` package, OpenSSL, ImageMagick and QEMU. Run `make check-gateway` for pairing and reboot tests against a local server. Use `make check-provider-keys` for stored credentials and `make check-monid-tools` for the desktop tools.

`make check-gateway-live` contacts the public relay with synthetic data. It makes no paid model request. The separate [Monid smoke test](monid.md#test-from-the-host) can spend credit.

## Check both targets

- `make check-all` runs repository, x86 desktop, FAT import and kernel checks, compares six PowerPC QEMU frames with the host renderer, runs the USB emulation tests and packages Xenon media. Install QEMU for x86 and PowerPC, ImageMagick, dosfstools, mtools and sfdisk.
- `make check-xenon-all` adds direct ELF and XeLL boots in the [local Xenon emulator lab](xbox360.md). CI runs the portable QEMU tests.

The [Makefile](../Makefile) lists the complete set of checks. The [CI workflow](../.github/workflows/check.yml) lists the packages and commands used on Ubuntu.
