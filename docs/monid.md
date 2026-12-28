# Use Monid services

Open **Start → Run**. Try `/weather`, `/help` or `/issues` with the built-in samples before you [save a Monid key](gateway.md#store-a-key-on-the-guest).

**With a key, pressing Enter can spend credit.** Read the price on the button first. Only submit public information. The search field accepts up to 96 printable ASCII characters.

| Command | What to enter | What to do next |
| --- | --- | --- |
| `/weather` | A location | Adjust the temperature limit with the arrow keys and the rain limit with Page Up or Page Down. |
| `/help` | A compiler diagnostic | Browse Stack Overflow matches. **Tab** then **Enter** buys answers for the selected question separately. |
| `/issues` | A public GitHub repository as `owner/repo` | **Tab** adds or removes an item from the shortlist. **Page Down** opens the save review. |
| `/reddit` | A topic | Browse up to 25 posts with Page Up and Page Down. Editing the query and searching again costs another request. |

## Spending limits

The desktop apps and Terminal share five attempts per boot. Each reserves $0.002 before contacting Monid. A failed request or timeout still uses an attempt. Check the provider’s activity before retrying.

The counter lives in RAM. It resets on reboot and does not cover other clients. Set workspace spending limits at the provider too.

## Test from the host

**This can spend credit.** On a Linux host, set `MONID_API_KEY` in the environment or put a single `MONID_API_KEY=…` line in `~/.config/kui/monid.env` outside the checkout. Use a regular file owned by your user with mode `0600`, without quotes or an `export` prefix. Keep the key out of command arguments, terminal history, screenshots and build images.

Run `make monid-smoke` to try the [cookbook’s Reddit search](https://github.com/thesysdev/burn-the-chat-cookbook/tree/main/monid/reddit-times). The host client does free discovery and price inspection, then sends one capped `scrapecreators` request to `/reddit/search`. The default host and Terminal search request `output=omit` so the result list can exceed 64 KiB while the receipt stays small. The client prints the status and reported USD charge, or labels the listed price if billing is absent. Repeating the host command can incur another charge.

For the Terminal command only, if no Monid key is saved in kui, provide `MONID_API_KEY` through a trusted launcher or provision `/home/monid.env` with the same format and permissions. The host key stays on the host. This file is plaintext and a persistent home disk can retain older copies. Run `monid` in Terminal for the same search, or `monid provider /endpoint /home/input.json` for a specific tool. Add `-w` immediately after `monid` to use a connected ESP-AT station. The input is a JSON object up to 4096 bytes with optional `queryParams`, `pathParams` and `body` objects. The client prints no provider data and runs independently of OpenUI.
