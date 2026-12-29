<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/kui-wordmark-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="assets/kui-wordmark-light.png">
    <img src="assets/kui-wordmark-light.png" width="320" alt="kui">
  </picture>
</p>

kui is an experimental operating system with a Rust kernel and its own desktop. Ask for a network meter in **Run**, and kui turns the AI’s [OpenUI](docs/openui.md) response into a native window with live system data.

![The kui desktop in QEMU with System showing memory use and Pulse running twice a second](docs/desktop.png)

## Try kui in QEMU

Download the [v0.5.0 x86-64 ISO](https://github.com/zeyadhost/kui/releases/download/v0.5.0/kui-v0.5.0-x86_64.iso). Run this command in your download folder.

```sh
qemu-system-x86_64 -m 512M -smp 2 -cdrom kui-v0.5.0-x86_64.iso -nic none
```

Try **Pulse**, a built-in timer. It works offline without an API key. Files in this session last until you close QEMU.

1. Open **Start → Run**, type `/pulse` and press **Enter**.
2. Review the timer, press **Right** to see its schedule, then press **Enter** to approve both.
3. Choose **10 Hz** and approve the change. Watch the **Runs** counter speed up.

To try your own requests, [connect an AI provider](docs/gateway.md).

## Downloads and guides

- [Release notes](https://github.com/zeyadhost/kui/releases/tag/v0.5.0), [checksums](https://github.com/zeyadhost/kui/releases/download/v0.5.0/SHA256SUMS) and [changelog](CHANGELOG.md)
- [Xbox 360 ZIP](https://github.com/zeyadhost/kui/releases/download/v0.5.0/kui-v0.5.0-xbox360.zip) and [boot instructions](docs/xbox360.md#running-on-a-physical-xbox-360). The Xbox port requires XeLL.
- [Desktop guide](docs/desktop.md), [build instructions](docs/build.md) and [all documentation](docs/README.md)

## Licenses

The kui kernel and logo are licensed under [MIT](LICENSE).
Icons from SE98 are licensed under GPL-2.0, not MIT.
See [third-party licenses](docs/licenses.md) for the fonts, artwork, firmware and bundled software.
