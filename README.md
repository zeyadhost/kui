<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/kui-wordmark-dark.png">
    <img src="assets/kui-wordmark-light.png" width="320" alt="kui">
  </picture>
</p>

kui is an experimental x86-64 Rust kernel. It renders OpenUI Lang directly in a framebuffer desktop and can keep generated tools on the desktop state disk.

Download the bootable ISO from [GitHub Releases](https://github.com/zeyadhost/kui/releases). Limine offers the default Compact desktop and a Classic entry.

## Run from source

Install Rust, QEMU, xorriso, Python 3, GNU binutils, and a C compiler. OVMF is optional for UEFI.

```sh
rustup target add x86_64-unknown-none
make demo
```

For file viewers, run `python3 scripts/make-data.py build/data.iso` once, then `KUI_DATA_DISK=build/data.iso make demo`. Choose **Start → Open file...**, select a file and approve the read-only grant. Reuse the same image with `KUI_DATA_DISK=build/data.iso ./scripts/run.sh --no-bridge` and reopen the viewer from **Start → Apps**. Regenerating the image changes its identity.

With the data image attached, type `/linux /data/server.log` in Run. The bundled Linux ELF previews the beginning and end of that file offline. The path is a read-only grant for that launch. A program supplied via `KUI_LINUX_ELF` receives the same path in `argv[1]`. To include a local file, create a separate image with `python3 scripts/make-data.py build/extra.iso --include notes.txt` and set `KUI_DATA_DISK=build/extra.iso`.

In Run, `/linux /data/server.log | words` counts words and `/linux /data/metrics.csv | lines` counts newline characters, including the CSV header. These two commands use the bundled reader and text utility offline. The reader opens the file and the utility reads only from its stdin pipe. Run `make check-kernel` to exercise blocking, peer exit and pipe transfers in QEMU.

Start → Examples has demos that run without an API key. For live prompts, set `OPENUI_API_KEY` on the host and run `make run`. The host bridge uses the key to contact OpenUI Gateway over HTTPS and talks to the guest over COM1. Start → Gateway setup shows the connection state. The VM state disk defaults to `${XDG_DATA_HOME:-$HOME/.local/share}/kui/widgets.img`. Set `KUI_WIDGET_DISK` to use a different image.

Use `./scripts/run.sh --no-bridge` to run saved tools offline. On physical hardware, live prompts require a host bridge connected to COM1. Input, battery, and network support depend on the hardware.

`make check` runs the repository checks. [Contributor instructions](AGENTS.md) For icon regeneration use `make icons` with librsvg and ImageMagick. For the Compact font source and tool versions see [source.json](assets/fonts/compact-ui/source.json) and [pack-ui-font.py](scripts/pack-ui-font.py).

## Licenses

The kernel and the kui logo use [MIT](LICENSE). Papirus artwork uses [GPL-3.0](assets/icons/papirus/LICENSE) and its [source catalog](assets/icons/catalog.tsv) lists the original icons. Inter glyph atlases use the [SIL Open Font License 1.1](assets/fonts/compact-ui/OFL.txt).
