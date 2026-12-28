# Save Intel 8260 boot logs

The [lab entries](wifi-lab.md) keep history in memory by default. Press **F1** to read the console.

The last 512 display rows stay in RAM until reboot, even if log export fails. Long lines wrap. The viewer hides Wi-Fi names by default. Only the lab flag `wifi-ssid=show` enables them on screen and in local F1 history. Run `make check-boot-console` with the lab test dependencies and ImageMagick to capture the live console and its history under KVM.

To compare names, press **E** on a lab entry, append `wifi-ssid=show` to its existing `cmdline:` and press **F10**. The live display and **F1** history now show quoted names (hex for binary names) until reboot. On a miss they show the requested length in bytes, first and last characters and the nearest observed length minus the requested length, including observations outside the list. A difference of zero means equal lengths only. Serial, USB and online logs omit names and hints. Redact the screen before sharing photos.

## Export to USB

**Optional USB fallback.** Add `wifi-log=usb` instead of `wifi-log=online`. Boot the lab kernel from the internal ESP or another device. The [exporter](../kernel/src/drivers/lab_log.rs) only considers USB mass storage that reports removable media on xHCI. It never selects an internal drive.

1. Before powering on, attach one writable FAT32 volume with the exact filesystem label `KUI-LOG`, a free root directory entry and at least 1 MiB free. Use a spare stick. No boot files are required. The volume can occupy the whole stick, a primary FAT32 MBR partition (type 0x0b or 0x0c) or a GPT Basic Data or EFI System partition. The driver requires 512-byte sectors.
2. Select **kui (8260 probe)** or **kui (8260 wpa2)**. Check that `intel-wifi=probe wifi-log=usb` is on the command line. The dedicated `make lab-usb` image includes both flags. The second also enables the hidden prompts described below. Wait for the desktop, power off, then remove the stick.
3. On CachyOS keep the stick unmounted until you can mount it read-only. With one `KUI-LOG` volume attached, this copies the readable text from `/mnt/kui-log/KUIBOOT.LOG` to your home directory and unmounts the stick.

```sh
sudo mkdir -p /mnt/kui-log && sudo mount -t vfat -o ro,nodev,nosuid,noexec,uid=$(id -u) /dev/disk/by-label/KUI-LOG /mnt/kui-log && tr -d '\000' </mnt/kui-log/KUIBOOT.LOG >"$HOME/KUIBOOT.LOG" && sudo umount /mnt/kui-log
```

Each boot takes one of 16 preallocated 64 KiB slots in `KUIBOOT.LOG`. Each slot holds an ASCII header (sequence, build, entry and UTC epoch seconds when available), the boot banner and probe messages, then NUL padding. The log keeps firmware versions, status codes, AID, MIC results and register dumps. It excludes keyboard input and serial traffic. Sensitive lines are redacted before buffering. A long record ends with `[boot log truncated]`. After a power loss, a partially written slot stays occupied.

On first use kui creates the 1 MiB file in the root directory, updating the FAT and directory metadata. Keep the stick plugged in during creation. If power fails during allocation, check the filesystem before reuse. On later boots kui writes only unused log sectors, flushes and reads them back. Duplicate targets, a full file, a failed allocation or a write error produce `lab-log: ERROR`. The allocation search checks at most 524,288 clusters. After 16 boots, archive the log and remove the file to start a fresh one.

On success and failure, the lab console shows the USB sector size, LBA 0 signature, four MBR entries and whether LBA 1 contains `EFI PART`. A protective MBR requires a valid GPT. After a match, an append error identifies the transfer when available. Check the filesystem and media before retrying. The writer verifies the mirrored allocation chain and root directory when creating a file.

If no volume matches, look for the red **log export failed, no volume matched** banner before the desktop starts. The screen and serial console show the requested label, xHCI connection and storage counts, and which USB devices were skipped. The read-only inventory shows FAT32 and exFAT labels when it can read them. These diagnostics stay out of `KUIBOOT.LOG`. A failed export pauses for up to five seconds. Plug the stick in before boot. If no volume matches, kui retries discovery three times about 350 ms apart, rescanning unbound xHCI root ports each time. It never retries a write.

The optional [lab image builder](../scripts/make-lab-usb.py) still produces a bootable image with the log preallocated. Run `make check-lab-log` with KVM, QEMU with io_uring, OVMF, `sfdisk`, `dosfstools`, `exfatprogs` and `mtools` to test disposable images. Set `OVMF_DIR` to the directory containing `OVMF_CODE.4m.fd` and `OVMF_VARS.4m.fd` if it differs from `/usr/share/edk2/x64`.

## Upload a private boot log

**Private online boot logs.** Both lab entries default to local history. For an upload, use a clean Git build of `make wifi-probe`. Keep the dedicated token out of chat, Limine arguments, screenshots, shell history and the ISO.

1. In Cloudflare Pages, add `KUI_LOG_TOKEN` as a production **Secret** under **Settings → Variables and Secrets** and redeploy. Use a random 32–64 character value from letters, digits, hyphens and underscores. The [Pages instructions](https://github.com/zeyadhost/kui-website/blob/main/DEPLOY.md#private-lab-logs) describe the KV binding and authenticated GET.
2. On CachyOS with the ESP mounted at `/boot`, run `python3 scripts/setup-lab-log.py` as your normal user from the checkout. Enter the same token once at the hidden prompt and choose a separate vault phrase (12–63 printable US ASCII characters). Confirm the phrase. Run the command again to rotate the token. It uses Cargo and sudo and writes only the encrypted [lab vault](../kernel/src/drivers/iwl8260/log_record.rs) to `/boot/kui-log.vault`.
3. Include `module_path: boot():/kui-log.vault` on the installed WPA2 entry. The file must exist for Limine to load it. Use `cmdline: intel-wifi=probe wifi-wpa2=prompt wifi-log=online`. Optional `wifi-ssid=show` stays local. Do not combine online upload with the USB or HEAD flags.
4. Boot the entry, press **F2**, enter the SSID, enter the Wi-Fi passphrase twice and unlock the lab vault with its separate phrase. Press **Enter** after each hidden field. **Esc** cancels. With no vault module or a zero-filled 104-byte record, the probe skips the upload and reports `lab-log: ERROR no stored token, upload skipped` after DHCP. An unreadable or oversized vault module, invalid record or incorrect unlock phrase stops the probe before radio DMA starts.

**Recover a damaged lab vault.** Setup refuses to replace an unrecognized file, including one with a bad header or the wrong size. On CachyOS, confirm that the ESP is mounted at `/boot` and that `/boot/kui-log.vault` is your damaged lab vault. If you cannot identify it, leave it alone and use a local lab entry without the vault module or `wifi-log=online`.

Move the damaged file to an unused name before repeating step 2. For example, run `sudo mv -nT /boot/kui-log.vault /boot/kui-log.vault.damaged`. If the backup name already exists, the move skips the file. Choose another name and confirm the original path is clear before running `python3 scripts/setup-lab-log.py`. Recreate the module before booting the online entry.

The fixed-size record uses PBKDF2-HMAC-SHA256 with a random salt and 600,000 iterations, then AES-256 key wrap with padding. Use a strong, independent phrase because someone with the ESP can test guesses offline. The probe wraps the credential again in RAM for the session. The session key also lives in RAM and cannot protect against arbitrary DMA. Saved home and the Gateway vault stay offline.

After a verified DHCP ACK, kui sends one HTTPS POST to `https://kernelui.pages.dev/api/lab-logs`. The body contains up to 60 KiB of redacted text through the ACK, including hardware details and the assigned address. The header `X-Kui-Build` identifies the Git revision. DNS, TCP and TLS share a 15-second deadline. A timeout can leave delivery uncertain. There is no automatic retry or USB fallback.

Check **F1** for the final HTTP status or failure line. The guest waits for complete response headers before reporting HTTP 201. It shows a complete first JSON line only for recognized Pages replies and hides incomplete or unexpected content to prevent credential reflection. The same credential permits reads and writes. GET with `?limit=1` returns the newest available record. KV replication can delay visibility. Records expire after 24 hours. Pages receives the boot banner and the successful attempt through the DHCP ACK. Prompt messages, failed attempts and shutdown diagnostics stay local even when a second attempt succeeds.
