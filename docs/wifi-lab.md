# Intel 8260 lab setup

For normal desktop use see the [Wi-Fi image guide](wifi.md). The diagnostic build can transmit to the strongest eligible access point. Test only in a controlled radio environment where you have permission.

## Boot the probe

Run `make wifi-probe` and boot `build/kui-wifi.iso`. Select **kui (8260 probe)**. This sets `intel-wifi=probe` in Limine.

The 8260 reads its board configuration during INIT. On cards with location-aware regulatory support (LAR), it then asks the running firmware for the current channel profile. A missing or invalid required profile stops the scan. A CHUB notice appears in F1 and leaves passive scans running. On LAR cards, kui asks for the current profile once more before joining if a notice arrived during the query or scan. A valid reply covers notices received during that refresh. The driver logs matching repeats during station setup and checks the selected channel against the new permissions. A failed refresh or a restricted channel blocks the join. Once authentication starts, any new notice stops transmission until a fresh scan. kui never sets a country or overrides firmware power limits.

The scan is passive. It covers permitted channels from 1–13 on 2.4 GHz (12 and 13 are listen-only) and 36, 40, 44, 48, 149, 153, 157, 161 and 165 on 5 GHz. Each nonempty pass gets up to five seconds. **Listen only** means kui can hear that channel but will not join. Joining requires a 20 MHz primary with active operation allowed by the board and any required firmware profile. DFS and radar channels are excluded. For indoor-only channels, add `wifi-indoor=confirmed` to the entry only when operating indoors. This flag cannot grant any other permission. Channel 14, DFS channels and 6 GHz are outside the scan. A short passive scan can also miss a beacon.

With only `intel-wifi=probe`, the probe selects the strongest eligible infrastructure beacon with a visible SSID and compatible basic rates. It uses the lowest basic rate for Open System authentication, then sends an association request only after a successful local TX completion and a matching transaction 2 response with status zero. It stops after the response or a bounded failure. There is no second AP attempt.

An unanswered Open System authentication request gets one retry after a successful TX completion and a 500 ms matching-response timeout. Each attempt reports its number. A timeout distinguishes zero received frames from frames that failed the match. The firmware notification length alone cannot identify an auth reply. A delayed transaction 2 from the same AP can satisfy the second attempt because there is no request identifier. A failed TX or explicit rejection ends the attempt.

Open System replies are unauthenticated. A matching response with status zero does not prove who sent it or whether it belongs to this exchange. Check the AP log independently before claiming that the AP accepted the station.

The probe runs before storage initialization. With `intel-wifi=probe` the lab kernel uses a RAM-only `/home` for the entire session, even if the radio is absent. It skips the saved Gateway vault and refuses later USB home mounts. Reboot into plain **kui** to use your saved files. The probe has no IOMMU isolation.

Ordinary probe failures return to the desktop. If two attempts to disable PCI bus mastering cannot confirm that DMA is off, the lab kernel keeps the ring and firmware pages reserved and halts before desktop networking starts. This halt precedes USB initialization, so the register dump is available only on screen and serial. Power off and select plain **kui** on the next boot to skip the probe.

## Test WPA2 on an isolated network

**Optional WPA2 lab exchange.** We recommend an isolated access point you control and a disposable passphrase for each test. If you use a disposable passphrase, remove or rotate it on the access point after every attempt, including failed or interrupted tests. The probe sends message 2 before it can verify the AP in message 3. A matching SSID alone cannot establish the AP's identity.

On the probe entry, press **E**, append `wifi-wpa2=prompt` to the existing `cmdline: intel-wifi=probe` line and boot with **F10**. If both flags are already set, just boot the entry. Check Caps Lock and the US keyboard layout first. The built-in keyboard uses Shift for capitals and ignores Caps Lock during the prompt. To check the layout in plain **kui**, press **F3** and try harmless sample characters. Never type the passphrase in Terminal or put it in a boot entry. USB keyboards start later.

Press **F2**, type the SSID (1–32 printable ASCII characters) and press **Enter**. Type the passphrase twice, pressing **Enter** after each entry. Use 8–63 printable ASCII characters. All spaces count. Each field is hidden and times out after 120 seconds. **Esc** cancels.

You have three passphrase attempts in total. A mismatch discards both entries and asks again without transmitting. If the four-way exchange fails, including a missing message 3, kui first verifies DMA is off and releases the old buffers. If an attempt remains, press **F2** for one fresh exchange or **Esc** to stop. Enter the passphrase twice again. The SSID and any wrapped upload token carry over. The probe repeats the scan and association with a fresh nonce. Setup and shutdown failures never trigger a retry.

At the lab WPA2 prompt, kui first matches the exact SSID across both passes, including spaces and case. It reports which bands heard the name, including incompatible beacons. It then selects the strongest matching infrastructure AP with compatible basic rates, valid beacon timing and WPA2-PSK with CCMP and no mandatory management frame protection. If the network is missing or none of its APs qualify, kui tells you which happened and stops before authentication. It never switches to a different name.

The scan list holds up to 64 access points with channel, RSSI and match status. Selection runs independently of that limit. The selected AP can be weaker than the strongest observation for its name. Network names stay on the local display. Redact them before sharing photos.

The probe uses RDRAND for a fresh station nonce. During the exchange it accepts only EAPOL-Key traffic from that AP to this station. It checks the replay counter, nonce and message 3 MIC, then verifies the wrapped RSN element and group key field. The prompt and handshake use temporary buffers that are wiped on drop.

**CCMP and DHCP lab.** With the same WPA2 flags, a successful message 4 transmit result now starts a [single DHCP transaction](../kernel/src/drivers/iwl8260/ccmp.rs). The driver submits the pairwise temporal key and group key to the 8260. It asks the device to encrypt DISCOVER and REQUEST and requires CCMP decryption and MIC success on replies. It rejects replayed packet numbers. A matching OFFER triggers REQUEST. Only a matching ACK prints the assigned address. After any requested HTTPS exchange, the probe shuts down without configuring a desktop interface or renewing the lease.

## Pair the lab client

**Pair and ask on an 8260 lab boot.** Use the kernel and modules from `make wifi-probe` in a separate **kui (8260 Gateway)** entry with `intel-wifi=probe wifi-wpa2=prompt wifi-gateway=pair`. Keep the other entries for regular use. This mode keeps home and the saved vault offline, rejects log export flags and uses a session key in RAM. It sends **one** fixed request for a six-word greeting to `google/gemini-4-neon-free` after phone approval. The Gateway account may be charged. Do not share or photograph the code.

1. Press and release **F2**. Enter the exact SSID, passphrase and passphrase again. Press **Enter** after each hidden field. Each prompt waits 120 seconds. A passphrase typo can be corrected within three pairs of entries.
2. Look for both firmware ALIVE lines, scan results (up to five seconds per band), association status 0, M3 MIC verified, M4 TX, both CCMP installs and a verified DHCP ACK with an address. M3 timeout can mean a wrong password or a lost reply. An OFFER or ACK timeout means no lease. Each DHCP receive waits 3–5 seconds. After a confirmed transmission and a missing reply, kui retries that phase once. A NAK or transmission failure stops it immediately.
3. Two independent DNS/TCP/TLS checks send anonymous `HEAD /v1/models` requests to `api.thesys.dev`. A 401 here proves HTTP connectivity. Each check and the separate relay publish have a 15-second limit. Check DNS, TCP refusal, or TLS and UTC at the step named. A rejected publication shows the HTTP status.
4. After `publish HTTP 200`, open [kernelui.pages.dev/pair](https://kernelui.pages.dev/pair) on your phone. Enter the large eight-character code (`XXXX-XXXX`), select **Check code**, compare the code, then enter your Gateway key on the phone and select **Encrypt and send**. The guest polls at three-second intervals for up to five minutes from key creation. The code bypasses serial and F1 history. A relay 404 means the session is no longer available. A failed pre-prompt attempt can offer **F2** once after DMA stops. This starts a fresh association with the same SSID and asks for the passphrase twice again. **Esc** declines.
5. Expect `TLS ready, prompt sent`, `prompt HTTP 200`, then `first model chunk received`. Allow up to 60 seconds for the model exchange. A prompt 401 indicates the credential was refused. An empty or cut-off reply and an unsupported statement have separate diagnostics. No model POST is retried. On success the radio stops, the desktop opens **Gateway reply**, and **F1** shows `first statement rendered, done`. Use **Up/Down** for history and **Esc** to return.

The [bounded client](../kernel/src/drivers/iwl8260/gateway.rs) accepts one literal `root = Text("...")` with up to 96 printable ASCII bytes, without escapes or further statements. It uses the existing phone protocol and SSE reader, a 64 KiB HTTP read ceiling, an 8 KiB relay body limit and at most 4,096 protected data transmissions including DHCP. The packet number continues across TX ring wraps. This leaves the desktop without a wireless interface.

After `make wifi-probe`, run `python3 scripts/check-wifi-https.py --gateway` with Python cryptography, OpenSSL, ImageMagick and QEMU. The fixture uses a temporary CA, a simulated phone and a local streaming server. It checks the rendered text pixels and keeps the synthetic state disk unchanged. It cannot verify physical queue wrap, AP behaviour during the wait, live relay availability or model output.

**Optional HTTPS test.** Add `wifi-https=check` to the WPA2 lab entry to send one `HEAD /` to `kernelui.pages.dev` after the ACK and before radio shutdown. The [lab client](../kernel/src/drivers/iwl8260/https.rs) uses the DHCP subnet, router and DNS server. It gives DNS, TCP and TLS a shared 15-second deadline and limits the exchange to 249 additional TX slots. It requires valid UTC. The kernel builds the same pinned BearSSL sources as Gateway with freestanding flags. Only the lab image links [smoltcp 0.14.0](../assets/smoltcp-LICENSE) with IPv4, Ethernet, TCP and DNS. Keeping the boot connection local to the probe lets the normal NIC and userspace sockets start independently after shutdown.

Run `python3 scripts/check-wifi-https.py` after `make wifi-probe` with QEMU and OpenSSL. The disposable guest uses virtio, a synthetic DNS answer and a local TLS 1.2 server. It checks a successful HEAD, rejects a wrong hostname and unlocks a synthetic vault, checks 103 followed by 201 and a chunked 401, suppresses a reflected credential on 502, rejects cut-off headers, and hides truncated diagnostics. A simulated first handshake failure exercises the retry prompt and verifies that only the successful attempt reaches the server. Missing, placeholder, damaged and oversized vaults open no connection. Set `KUI_PAGES_DIR` to a checkout of kui-website with Node 22 installed to pass the 201 and 401 cases through the Pages handler and read back the accepted log from in-memory KV. The [frame tests](../openui-core/tests/iwl8260/protected_data.rs) cover CCMP framing, replay and queue limits separately. On the Latitude 5450, the [online lab boot](evidence/2026-12-16-wifi-online-latitude.md) uploaded its log over HTTPS and displayed HTTP 201.

## Test a metered request

**This can spend credit.** The lab looks up the latest public release of `zeyadhost/kui` through [litescrape /github/releases](https://api.monid.ai/public/v1/providers/litescrape/endpoints/%2Fgithub%2Freleases). The radio shuts down before Run opens. Authorize the call at boot and use `/monid` in Run to reopen the receipt without another charge.

1. Build with `make wifi-probe`. On CachyOS run `python3 scripts/setup-lab-log.py --monid` once. Enter the API key once, then enter a separate unlock phrase twice. The tool writes the encrypted key to `/boot/kui-monid.vault`. Keep credentials out of the command line, source tree, images and screenshots.
2. On the installed lab entry add `module_path: boot():/kui-monid.vault` and use `cmdline: intel-wifi=probe wifi-wpa2=prompt wifi-monid=prompt`. Leave out the Pages upload and HEAD flags. Persistent home and the Gateway vault stay offline. The lab has no DMA isolation for secrets in RAM.
3. Press F2. Enter the SSID, enter the Wi-Fi passphrase twice, then type `/monid` and press Enter at the quote. Enter the Monid vault phrase. All fields are hidden. Enter alone at the quote skips the call.
4. After DHCP the lab checks that its boot slot is free before contacting Monid. It reserves one of the five slots only after a free inspection confirms the fixed $0.000150 USD quote. A rejected quote leaves the slot free. A failed or timed-out run keeps it reserved. The pending card appears before one `/v1/run` with `maxCost` set to that quote. Each HTTPS exchange has a 15-second I/O deadline and a 64 KiB body limit. No retry. Check Monid runs after an ambiguous failure.
5. The desktop shows the quote beside the reported charge, or **Unreported** if billing is absent. Run time excludes inspection. The only provider text represented is a compact release tag (`v0.M.P`, M and P from 0 to 15, excluding 0.0.0). Other tags show as unavailable. Without a lease or key, or on failure, **Saved capture** shows the [saved public GitHub release](../kernel/src/monid/capture.txt) and its UTC timestamp. This came directly from [GitHub](https://api.github.com/repos/zeyadhost/kui/releases/latest). It has no Monid charge record.

On the print host use the same revision. Type the eight characters from the window in place of CODE. The code carries the summary with a transcription check. It can repeat and provides no proof of payment. Printing is a separate operator action and makes no Monid request.

```sh
cargo run --locked -p openui-core --example openui-paper -- --monid CODE --file receipt.pwg
# To send one sheet instead, substitute your printer URI.
cargo run --locked -p openui-core --example openui-paper -- --monid CODE --printer ipp://printer.local/ipp/print
```

After `make wifi-probe`, run `python3 scripts/check-monid-lab.py` for a local TLS fixture with a fake key and simulated lease. The test writes the fixture and saved-capture sheets under `build/`. It bypasses the radio and never contacts Monid or a printer.

## Save diagnostic logs

See [boot log export](wifi-logs.md) for local, USB and online storage.
