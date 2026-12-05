# Device presence and cache pressure

In custom Normal mode, each valid peer frame with a nonzero source node
advances the source's last-heard time, even when its reported values did not
change. Gateway TX, echo, link ACK, invalid link frames, UART queries and
reads from cache do not establish presence. A confirmed forwarded route
updates the same logical device; equal addresses on unrelated lines do not.
The directory works without a host or tracing. A new address queues one
background identity read unless a usable identity was already reported.
An actual identity reply to a subnet bitmap satisfies that peer's pending
probe; transmitting the bitmap or seeing its link ACK does not. A
recognized identity drives the [block warmup](block-cache.md#startup-acquisition).

After more than 150 seconds without attributable RX, the next observation
is a **return**, not a new device. The interval is a reporting convention,
not evidence of a disconnect. Silence alone does not drop values or cause
polling. Address moves, conflicting identities, topology changes, and actual
mode changes invalidate obsolete directory entries. A gateway restart or
mode reset starts a new directory, not a durable inventory of installations.

There is room for 31 logical sources per physical port in a shared directory.
If the [block cache](block-cache.md) runs out of slots or payload bytes, it
may reclaim settings from a different endpoint only after at least **24 hours**
with no confirmed RX on any of its routes. This is a cache policy, not a
property of tN4. The identity and last-heard entry remain; a returning peer
can confirm its identity and refill its missing blocks. Subscribers receive
a cache resync, not synthetic zero values. If the directory itself fills,
the oldest equally quiet entry and its rows may be retired. If no entry
qualifies, keep the active entries and count the untracked RX or unstored
block. Reclamation is never a timer-driven purge.

## UART interface

Normal only, feature bit 18, tRPC method `544BF018`. All multibyte values
are little-endian. Seconds use the boot-relative 32-bit seconds clock, not
the shorter millisecond clock. Compute elapsed time modulo 2^32 within
one boot. A row is `port:u8 subnet:u8 node:u8 receive_ports:u8 last_seconds:u32`.
The mask includes the canonical port. Totals saturate at 64 bits.

| Operation | Body or response |
| --- | --- |
| Request, empty | `00 capacity:u8 used:u8 generation:u64 uptime_seconds:u32 untracked_rx:u64 cache_evictions:u64 evicted_rows:u64 reporting:u8` |
| Request, `01 index:u8` | Echo the request, then the row if occupied. Dense indices are not stable identifiers. |
| Update, `00` or `01` | Disable or enable shared lifecycle reporting; echoes the setting. |
| Report | `kind:u8 generation:u64 uptime_seconds:u32`, followed by a row for new (1) or returned (2); resync (3) has no row. |

Subscribe before reading the directory. Read stats, indices zero through
`used - 1`, then stats again; retry if the generation changed. Normal RX
refreshes last-heard times but not the membership generation. A gap,
coalesced changes, a route merge, or reconnect requires a new snapshot.
Do not disable shared reporting when one client disconnects. Reading the
directory never sends a request on a field bus.
