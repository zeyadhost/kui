# Latitude 5450 · Intel 8260 online lab boot · 16 December 2026

The Latitude booted `kui (8260 wpa2 online)` from main at `63b2a5c`.
The [saved record](2026-12-16-wifi-online-latitude.json) carries the server
timestamp `2026-12-16T17:48:57.023Z`. Its log contains 59 lines (2,941 bytes).
The live feed expires each record 24 hours after it is written.

1. Both INIT and REGULAR firmware reported ALIVE.
2. The radio found the requested network on 5 GHz channel 40. The time
   event reported `TE START confirmed` and enabled management TX.
3. Open System authentication succeeded, followed by `assoc RX status=0 AID=1`.
4. The station received EAPOL M1, sent M2, verified the M3 MIC and sent M4.
5. The driver installed the pairwise and group CCMP keys. It verified the
   encrypted DHCP OFFER and ACK and obtained `10.28.182.96`.
6. The laptop then displayed `lab-log: online upload accepted (HTTP 201)`.
   The uploaded log ends at the DHCP ACK because the server response arrived
   after the client sent the log.
