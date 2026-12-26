# Kernel patches

Patches and one header for the radio's Linux 3.0.35 tree and the RTL8821CU driver. How they are applied:
[docs/building.md](../../docs/building.md) ("Kernel modules").

| File | Applies to | What it does |
|---|---|---|
| `01-kconfig-stubs-for-radio-config.patch` | Linux 3.0.35 (boundarydevices/linux-imx6, `imx_3.0.35_4.1.0`, commit in `../linux-commit.txt`) | Kconfig stand-ins so the radio's own kernel configuration is accepted |
| `02-btusb-match-realtek-combo.patch` | same | `btusb` also binds to Realtek combo dongles whose Bluetooth class is set on the interface |
| `03-bluetooth-enable-mgmt.patch` | same | Turns on the Bluetooth management interface by default |
| `04-cfg80211-assoc-req-ies-in-new-sta.patch` | same | Back-port of Linux 3.1's "send the association request IEs with a new AP station" (NL80211_ATTR_IE in NEW_STATION), which hostapd needs to start WPA2 for a station the driver associated itself |
| `10-rtl8821cu-for-linux-3.0.patch` | RTL8821CU driver ([axiomware/RTL8821CU_driver_v5.8.1](https://github.com/axiomware/RTL8821CU_driver_v5.8.1), commit in `../rtl8821cu-commit.txt`) | Back-port of the driver to Linux 3.0 |
| `11-rtl8821cu-ap-no-monitor-on-linux-3.0.patch` | RTL8821CU driver (after 10) | On Linux < 3.3 refuses hostapd's monitor interface, so hostapd uses its device-SME mode (station joins reported by the driver). Built with `-DRTW_USE_CFG80211_STA_EVENT` (scripts/build-all.sh) |
| `12-rtl8821cu-ipv6-wmm-priority.patch` | RTL8821CU driver (after 11) | Picks the Wi-Fi (WMM) queue from the IPv6 traffic class too, as it already did from the IPv4 TOS; the iPhone link is IPv6, so wcpd's marked touch and timing packets go out in the voice queue (W017) |
| `13-rtl8821cu-usb-rx-batching.patch` | RTL8821CU driver (after 12) | Received packets wait up to about 3 ms (the driver's own: about 1 ms) to share one USB transfer, for fewer interrupts while CarPlay video streams; module parameters `rtw_wcp_rxagg_to`/`rtw_wcp_rxagg_size`, `0` = the driver's own; card `wcp-ap.txt` line `nobatch` (W018, unproven on the car) |
| `14-rtl8821cu-ap-only-no-mp-p2p-brext.patch` | RTL8821CU driver (after 13) | (W033, flash space) Turns off Realtek's factory test mode (MP), Wi-Fi Direct (P2P, and Wi-Fi Display with it) and the client bridge (BR_EXT); the access point needs none of them. Debug lines and module parameters stay. `WCP_DRIVER_FULL=1 scripts/build-all.sh driver` builds without it. Unproven on the car |
| `compiler-gcc9.h` | Linux 3.0.35 (`include/linux/`) | Lets the old kernel build with GCC 9 |

## Licence

These patches modify the Linux kernel and the RTL8821CU driver, so they are licensed under the **GNU General Public
License, version 2** (GPL-2.0), the licence of the code they change.

`compiler-gcc9.h` is an adapted copy of the Linux kernel's own `include/linux/compiler-gcc4.h` (Linux kernel
authors, GPL-2.0).
