# Connect an AI provider on PC

The local examples work offline. For a request in your own words, kui can send the prompt and system information to OpenUI Gateway or Nebius. Your provider may charge you. Keep secrets out of requests.

## Boot with networking

Close the offline VM first. From the folder containing the [release ISO](https://github.com/zeyadhost/kui/releases/tag/v0.5.0), start QEMU with a network adapter and a CPU that supports RDRAND.

```sh
qemu-system-x86_64 -m 512M -smp 2 -cdrom kui-v0.5.0-x86_64.iso -nic user,model=e1000 -cpu max
```

This session forgets the pairing when it closes. For a persistent home, [build from source](build.md) and use `./scripts/run.sh --no-bridge` on a host with KVM and RDRAND.

In **System**, check **Network** for an IPv4 address and **Clock** for correct UTC. Press **F3** and try `resolve example.org` to check DNS.

## Pair with OpenUI Gateway

1. Choose **Start → Gateway setup** or enter `gateway pair` in Terminal.
2. On your phone, open [the pairing page](https://kernelui.pages.dev/pair). Enter the eight characters on the desktop within five minutes. Check the code on both screens.
3. Enter your Gateway key on the phone only. Compare the fingerprint on kui with the first eight hexadecimal digits of your key’s SHA-256 digest. Anyone with the code can send the first reply. If the digits differ, choose **Forget** and start again.
4. In **Start → Run**, try `make a network meter`. The desktop draws the controls as the reply arrives.

In Terminal, `gateway status` shows the storage mode and `gateway key` shows the fingerprint. Use `gateway forget` to clear the local pairing.

## Store a key on the guest

**Treat the home image and its backups as credentials.** The Gateway vault and its wrapping key live on the same disk under `/home/.kui-gateway`. The disk is unencrypted. Someone with a copy can recover keys, including older versions after deletion. Revoke unwanted keys with the provider.

Nebius and [Monid](monid.md) require a persistent home. Open **Start → Run** and enter `/keys`. Wait for **API keys** before typing a secret. Select **Monid** or press **Tab** for **Nebius Token Factory**. Enter the key and press **Enter**. **F2** reveals or hides the current entry. Reopen the same window to replace a key or press **Delete** twice to forget it.

Run uses the paired Gateway first, then a saved Nebius key. Without either, it uses the host bridge if connected or offers local examples. Monid is for specific data services.

## Use a key on the host

Boot an unpaired guest without a saved Nebius key. Set `OPENUI_API_KEY` in the host environment and run `make run` from the [checkout](build.md). The key stays on the host.

For a Nebius configuration file, run `./scripts/run.sh --nebius`. The bridge reads `~/.config/kui/nebius.env`. It must be a regular file owned by you with permissions `0600`. Put each of these values on a separate line as unquoted `NAME=value` pairs.

| Name | Value |
| --- | --- |
| `OPENUI_API_KEY` | Your key |
| `OPENUI_BASE_URL` | `https://api.tokenfactory.nebius.com/v1` or `https://api.tokenfactory.us-north1.nebius.com/v1` |
| `OPENUI_MODEL` | The model identifier from your provider |

The bridge appends `/chat/completions` to the base URL.
