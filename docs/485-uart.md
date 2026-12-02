# 485 MCU bridge

Model 485, hardware profile 1 runs the common Embassy Normal/Raw bridge over
UART0. It is firmware for the LPC2146 on the carrier, not for its Linux host.
Never select a 482 image on the basis of a matching processor or Git revision.

| Field bus | Terminals (common, tN4) | Capture | RX | TX |
| --- | --- | --- | --- | --- |
| Boiler / 0 | 1, 2 | T0.CAP1 | P0.4 | P0.28 |
| 1 | 3, 4 | T1.CAP1 | P0.11 | P0.13 |
| 2 | 5, 6 | T0.CAP2 | P0.6 | P0.22 |
| 3 | 7, 8 | T1.CAP0 | P0.10 | P0.17 |

The [485 installation manual, pp. 7-9](https://www.watts.com/dfsmedia/0533dbba17714b1ab581ab07a4cbb521/42928-source/485-d-03.pdf#page=7)
specifies **four** bus inputs. Terminals 9-14 are three alert contacts.
The stock MCU contains a fifth link handler; it is not evidence of another
field connector. This image never muxes, captures, acknowledges or transmits on
that channel. Source 5 in diagnostics is the gateway, not a bus.

## UART dialects

The first ordinary request can arrive at 9600 8N1. Both host dialects
share [baud recovery](tpck-bridge.md#baud-acquisition). They differ in how
the selector, timestamp and TPCK header are interpreted:

| Context | Type 1 selector | Four-byte LE timestamp | Length and type |
| --- | --- | --- | --- |
| Normal, original 485 host | Bus **mask**: 01/02/04/08; 3f selects all field buses | Captured in tenths of a second; host TX stamp ignored | Literal |
| Normal, tRPC and opt-in trace | Trace uses physical **index** 0-3 | Trace time in milliseconds | Escaped |
| Negotiated Raw | Physical **index** 0-3; Base alone also accepts 3f broadcast | Capture time in milliseconds; host TX must use zero | Literal |

Normal accepts stock native and tRPC records interleaved. A stock native
record has service 0, selector, timestamp, then the tN4 header and body.
It must have the exact native length. Stock RX records carry a one-bit bus
mask; stock host TX frames that reach the ACK slot are also reflected to
the host. A reflection is not an application reply. Holding one pending
request per selected line lets multi-bus requests be admitted together
without replacing another host's queued operation. Rejected submissions
produce the stock one-byte type 1 error (01). Normal trace identifies these
transmits separately (origin 6). Negotiating Raw replaces the stock stream
with Base or Extended Raw until the host returns to Normal.

The stock private tRPC requests 1000-1003 hex remain distinct from gateway
management. AlertInput reads each contact with its own polarity switch;
SystemStatus/NetworkStatus reports drive the corresponding indicators.
The 485 reset button is **not** a 482 Test button. Manufacturing type 2
signal-test commands do not drive arbitrary outputs, reset the Linux host
or alter its network configuration.

## Build and test

`TEKMAR_BUILD_REVISION=$(git rev-parse HEAD) make check-485` builds the
flash-linked binary and Intel HEX, verifies the target record/vectors and
exercises four independent transceivers on the ARM emulator at 9600 and
187500. The same chip ID is used by several different boards. Check both
the model/profile and image placement before programming; a RAM-linked
file is never a flash image.
