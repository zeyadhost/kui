# Build kui from source

For a prebuilt PC image, use the [QEMU quick start](../README.md#try-kui-in-qemu). These instructions assume an x86-64 Linux host.

## Check a release download

If you downloaded the ISO or Xbox archive, save `SHA256SUMS` from the same release beside it. Run `sha256sum -c --ignore-missing SHA256SUMS` in that folder and check that your file shows `OK`.

## Build the PC ISO

Install Git, Rust with rustup, GNU Make, GCC, binutils, Python 3, xorriso, ImageMagick, curl, GNU tar, patch, xz, bzip2 and flock. Install QEMU for x86 to run the image. OVMF enables UEFI boot.

```sh
git clone https://github.com/zeyadhost/kui.git
cd kui
rustup target add x86_64-unknown-none
make iso
```

The first build downloads Limine and the sources for bundled applications. The output is `build/kui.iso`, bootable with BIOS or UEFI.

## Run the desktop

Run `make demo` from the checkout. Open **Start → Examples → Hardware** to watch the guest’s memory use. Close the QEMU window to exit.

The launcher saves your [home directory](files.md) and desktop state in `${XDG_DATA_HOME:-$HOME/.local/share}/kui/`. The files are `home.img` and `widgets.img`. Set `KUI_HOME_DISK` and `KUI_WIDGET_DISK` to choose other paths.

If you previously paired an account, the guest can still send requests to that provider in a demo. To start with fresh images, use a new directory.

```sh
state=$(mktemp -d)
KUI_HOME_DISK="$state/home.img" KUI_WIDGET_DISK="$state/widgets.img" make demo
```

For a live host bridge, [configure a provider](gateway.md#use-a-key-on-the-host) and use `make run`. To skip the bridge, use `./scripts/run.sh --no-bridge`. Both commands enable guest networking.

## Build the Xbox 360 version

Install the [PowerPC toolchain and media tools](xbox360.md) and run these commands in the same checkout.

```sh
rustup component add rust-src
make all-targets
```

This builds the PC ISO, `build/kui-xenon.elf` and XeLL boot media in `build/xenon-dist/`. Writing a USB image erases the destination drive.

See [tests](testing.md) for QEMU checks and [architecture](architecture.md) for the source layout.
