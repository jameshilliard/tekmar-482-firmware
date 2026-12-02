# 485 MCU Management Firmware

The 485 MCU has its own flashable UART management firmware. It accepts
original 485 and 482 tRPC records on one UART0 connection, with no mode
switch. It is **not a replacement for the 485's tN4 gateway services**.
The distributed 482 images do not accept 485 factory commands.

### Building

```sh
TEKMAR_BUILD_REVISION=$(git rev-parse HEAD) make check-485
```

The flash artifacts are `target/images/485.bin` (flat binary at address
zero) and `target/images/485.hex` (Intel HEX). `make image-485` builds
only the flash artifacts. The optional `make check-ram BOARD=485` uses
the same board code but links at `0x40001000`; **never flash that file**.
Both images identify as model 485, profile 1: check the vectors as well
as the identity to distinguish the two layouts. None of these build
commands connects to hardware.

This is for the 485's LPC2146, not an update for its Linux host. Keep a
verified stock recovery image and a working route into ROM ISP before a
bench installation. The public Python installer does not distribute or
auto-install this target. Never select a 482 target to program a 485.

### UART behavior

The first ordinary request works at 9600 baud, 8N1. The same
[TPCK baud acquisition](tpck-bridge.md#baud-acquisition) as the 482 can
recover at 187500 after undecodable activity and a quiet interval. A
complete checksummed receive frame confirms the new rate. Timer 0 supplies
the time base; sampling UART RXD0 does not require a tN4 or panel GPIO output.

| Packet | Routing in the trial |
| --- | --- |
| Type 1, service 0 | Requires the selector and four-byte timestamp, and checks the native frame length; does not drive tN4. The selector is retained as supplied, not translated to a 482 port number. |
| Type 2 | Recognizes the stock signal-test record lengths (1, 17 or 23 bytes depending on command). Never drives a factory output. |
| Type 6, methods 0x1000 through 0x1003 | Handles the 485 contact, recovery, system and network status methods. Unbound contacts are unknown (0xff); receiving a status report does not change an output. |
| Type 6, 482 requests | Supports protocol/firmware revision, FirmwareBuild, BridgeCapabilities and the explicit ROM handoff. Advertises zero active buses and only the handoff capability. |

Both protocols use TPCK. Stock 485 uses literal length and type octets;
482 tRPC escapes reserved values there as well as in the payload. On
input the discriminator uses the type after the length: the only supported
stock records with a reserved length are type 1 at lengths 47 and 53.
The checksum is verified once before dispatch. Replies keep their
protocol's header convention and the original order. ROM entry waits for
the complete reply and the UART shift register to drain.

The earlier SRAM bring-up verified the primary UART and clock on a physical
485 at 9600 baud: mixed stock and 482 queries, followed by a return to ROM
ISP. The flash and SRAM builds are tested from their respective reset
vectors at both rates in the ARM emulator. A physical cold boot from the
485 flash image and the 187500-baud path still need hardware validation.
To identify a running image, use `uv run --script tools/board.py identify PORT`.
The corresponding `enter-isp` command returns to the ROM after
the reply is fully transmitted. Neither command programs flash.

The 485 contact polarity, panel outputs, physical tN4 port mapping, bus
arbitration and normal device operations still need board-level validation.
