# Intel 8260 desktop Wi-Fi

This experimental build keeps the radio active and mounts a writable home. The standard PC ISO omits it. A complete connection, pairing and reply on the Latitude 5450 still need physical verification.

## Make a bootable USB drive

**Writing the image erases the entire destination drive.** Use a spare drive, check its model and capacity and disconnect other removable drives.

1. Install the [build dependencies](build.md) plus `sfdisk`, `dosfstools` and `mtools`. Run `make desktop-usb`. It builds the Wi-Fi kernel with the Intel firmware, packs the userspace modules and uses [make-home.py](../scripts/make-home.py) to create a blank tagged 4 MiB home in partition 2. The builder refuses to overwrite an existing image. Move the old image aside before rebuilding.
2. In GNOME Disks, select a spare USB stick with 512-byte sectors. Use **Restore Disk Image** to write `build/kui-8260-desktop.img` to the **whole stick**. This erases its contents. Leave the second partition unformatted if another OS asks. Eject the stick, unplug Ethernet and connect only this stick directly to the Latitude. Press **F12** at power-on and choose the UEFI USB device. Select **kui (8260 desktop)** or wait five seconds. Leave the stick in until shutdown.
3. Look for `desktop mode. Tagged /home mounted`. At the Wi-Fi prompt press and release **F2**. On the built-in keyboard enter the exact SSID, the passphrase, then the same passphrase again. Press **Enter** after each hidden field. Use the US layout and Shift for capitals. Each step allows 120 seconds. **Esc** cancels. There is no lab vault prompt.
4. Wait for `[net] Intel 8260 online, DHCP bound`. Open **Start → Gateway setup**. Check for `Network: Intel 8260` and `Keys will be saved in /home across reboots.` Pairing starts automatically on first use. Use **Pair** to try again. On your phone open [kernelui.pages.dev/pair](https://kernelui.pages.dev/pair), enter the eight characters within five minutes, choose **Check code** and compare both screens. Enter the Gateway key on the phone only and choose **Encrypt and send**. Keep the code private.
5. Check the SHA-256 fingerprint as described in the [pairing guide](gateway.md) and look for `Key saved in /home.` Keep the stick private because it contains both vault files. Restart from the same stick **without reflashing**, reconnect with **F2**, then open **F3** Terminal and run `gateway status`. Expect the same fingerprint and `(persistent)`. Open **Start → Run**, enter a prompt and press **Enter**. A real request can spend credit. Look for a generated window.

If you see `[net] Intel 8260 offline`, press **F1** to read the last Wi-Fi stage. Gateway reports `Intel 8260: Wi-Fi link down` and cannot switch to another NIC. A missing or ambiguous USB home disables the radio before firmware startup. Check that the stick is connected, has the original partition layout and is the only desktop image attached. Check the UTC clock if certificate validation fails.

The entry uses `intel-wifi=desktop wifi-wpa2=prompt home=desktop-usb`. It only accepts the image's two-partition USB layout and home marker. Custom entries with a separate tagged home can still use `intel-wifi=desktop wifi-wpa2=prompt`. The disposable probe keeps persistent storage offline. Mixing the two modes skips the radio.

This mode supports one association and one lease at a time. Lease expiry, a detected disconnect or a radio error takes the interface offline. After a clean stop, open **Start → Wi-Fi** and press **R** to scan again. A failed stop with bus mastering off keeps the DMA pages reserved and requires a restart. There is no DHCP renewal, group rekey or roaming. Shutdown checks PCI bus mastering before freeing DMA pages. Unconfirmed containment halts the machine with the pages reserved.

## Connect from the desktop

For an internal Limine entry, use the kernel and modules from `make wifi-probe` and set `intel-wifi=desktop wifi-wpa2=panel`. Use a tagged NVMe home partition or attach a separate tagged home disk before boot and leave it connected until shutdown. Boot from Limine. The desktop checks for a mounted, persistent home before starting the radio. Leave `home=desktop-usb` off this entry. That option selects the two-partition boot image above.

The Wi-Fi window opens and scans automatically. With the existing `wifi-wpa2=prompt` entry you can still use **F2** at boot, or cancel the early prompt with **Esc** and open **Start → Wi-Fi**. The disposable probe has no desktop connector.

- Click a network or use **Up / Down** and **Enter** to see its band, channel, signal and security. **R** scans again while disconnected. Use **Page Up / Page Down**, **Home / End** or the arrow buttons to browse up to 64 access points by signal. Hidden names get a placeholder. Details show why a row is view-only, including WPA3-SAE or required management frame protection. A transition network can join only through compatible WPA2-PSK/CCMP.
- For WPA2-PSK with CCMP, type the passphrase once (8–63 printable US ASCII characters). **Show** or **F2** reveals it locally. **Enter** connects. **Esc** goes back and clears the field. Keep the window private.
- Different access points can share a name, even on the same channel. On **Connect**, kui scans again and requires a fresh beacon from the same AP on the selected band and channel. If it moved or is no longer eligible, scan again and choose a row. Check the channel in **F1** or in the connected row. If a scan fails, the window marks the previous list as stale. **Esc**, then **R** starts a fresh scan from the details view.
- The desktop pauses while the radio works. An M3 timeout can mean a mistyped passphrase or a weak signal. M4 transmission alone cannot tell us whether the AP accepted it. **DHCP OFFER timeout** means no matching offer arrived. **DHCP ACK timeout** means an offer arrived but the server never confirmed the lease. **DHCP NAK** means the server explicitly refused it.
- Press **F1**, then **End** to see the last attempt. The public lines also go to serial. The scan summary counts beacons, rejected frames, distinct BSS entries, hidden names and security types. A plus sign means the table filled up. Each DHCP attempt counts received frames on the channel, EAPOL-Key frames, verified CCMP frames, IPv4 payloads and candidate replies on UDP 67 → 68. Drop counters separate missing PHY data, decryption, integrity, replay and protocol checks. Only a verified reply matching the transaction advances the exchange.
- The first DISCOVER requests a broadcast reply. After a confirmed transmission with no offer, the existing second DISCOVER requests a unicast reply. Both go to the broadcast address through the AP. REQUEST keeps the successful DISCOVER’s reply preference. F1 separates verified pairwise and group frames, ARP, IPv6 and unrelated UDP traffic. Group traffic alone cannot confirm authorization.
- The connected row stays at the top. Select it for IPv4 and DNS. Signal and nearby networks reflect the scan at connection time. Open **Start → Gateway setup** to pair, then **Run** to ask. **D** or **Disconnect** stops the radio. After a clean stop press **R**, select a row and type the passphrase again. The old lease, resolver, sockets and keys do not carry over.

## Test without a radio

For offline verification, install the [Gateway test dependencies](testing.md) and OVMF (set `OVMF_DIR` to the directory containing `OVMF_CODE.4m.fd` and `OVMF_VARS.4m.fd`). After `make iso` and `make desktop-usb`, run the following commands.

```sh
python3 scripts/check-wifi-boot.py
python3 scripts/check-gateway.py --desktop-wifi
python3 scripts/check-gateway.py --desktop-usb
```

The USB test boots a copy of the production image without an 8260 and checks storage selection and offline behavior. A separate fixture exercises the keyboard, pairing, reboot and rendered replies with a virtio stand-in, synthetic lease, simulated phone and local TLS server.

After `make iso`, run `python3 scripts/check-gateway.py --desktop-panel` with the Gateway test dependencies. QEMU uses a separate tagged USB home, synthetic beacons and a simulated radio with a local Gateway. It saves redacted window captures in `build/wifi-panel/`. The fixture reads synthetic board and region data, selects channel 40 at 20 MHz, changes both halves of the simulated PCI BAR across resets and exercises repeated scans after failed joins. It checks the tray icon through DHCP, disconnect and rejoin, then sends a Run request immediately after pairing. It also checks the F1 report when the client exits mid-request.

For the diagnostic boot entries, see [Intel 8260 lab setup](wifi-lab.md).
