# 485 UART bring-up

The 485 SRAM trial accepts original 485 and 482 tRPC records on the same
UART0 connection (9600 baud, 8N1). Selection is per packet, not per session.
It is a UART bring-up target, **not** a 485 flash release. The distributed
482 images do not accept 485 factory commands.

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

The SRAM image identifies itself as model 485, profile 1. The primary
485 UART and clock were verified on hardware by interleaving the stock
system/network queries with 482 identification and capability requests,
then returning to ROM ISP on that same connection. No tN4 writes are
needed for this test. On a running trial, use
`uv run --script tools/board.py identify PORT` or `enter-isp PORT`.
Stock contact polarity, panel outputs, physical
tN4 port mapping, bus arbitration and normal device operations still
need separate board-level validation. Do not install a 482 image on a 485.
