# Native tN4 field-bus framing

[Protocol layers](protocol.md) | [Device message catalog](tn4-frames.md) | [Host UART envelope](tpck-bridge.md#envelope)

At the MCU receive pin, idle is low and dominant is high. A nominal bit is
2,500 microseconds (400 bit/s). After seven recessive bits, a dominant
start of frame (SOF) begins a candidate. The receiver samples near the
center of each bit and re-centers on captured transitions.

```text
SOF | 32-bit header | 0..63 payload bytes | CRC-15 | delimiter | ACK | delimiter | EOF
 1        MSB first          MSB first      MSB first      0      0/1       0        7 x 0
```

Stuffing spans SOF, header, payload and CRC: a complementary bit interrupts
a run of five equal bits when another bit in the stuffed region follows.
Delimiter, ACK and EOF are not stuffed. For the CRC, start at zero, feed the
SOF one, then the **unstuffed** header and payload, MSB first, with polynomial
`0x4599` (15 bits, no final XOR). Equivalently start at `0x4599` when the
input starts at header byte 0. Do not include timestamp, port, delimiter or
ACK. See the [receiver](../src/tn4.rs) and [transmitter](../src/tn4/tx.rs).

Interpret the four header bytes as one **big-endian** integer:

| Bits | Meaning |
| --- | --- |
| 31:30 | Priority |
| 29:20 | Native message ID |
| 19:12 | Source subnet |
| 11:6 | Source node |
| 5:0 | Payload length in bytes; excludes header, CRC and trailer |

The physical bridge port and completion timestamp are captured by the gateway;
neither is in the header. A destination, when defined, is in the payload.
The same source and body may appear on two ports; retain both observations.
A link ACK means a receiver asserted the ACK slot, not that a thermostat
applied a setting. CRC success and trailer success are separate results.
Six consecutive dominant bits can also be an **error flag**, not a new
frame. A Normal-mode receiver or transmitter can signal a fault this way;
the delimiter ends after eight consecutive recessive bits. Raw mode does
not add error flags to the bus. See [link recovery](normal-mode.md#bus-compatibility)
for the fault and arbitration rules.

**Worked example.** A synthetic Rx record has type 01 and payload
`00 03 19 00 00 00 7d 71 23 42 05 82`: valid frame, port 3, timestamp 25 ms.
Header `7d712342` yields priority 1, ID `0x3d7`, subnet `0x12`, node 13,
and payload length 2. Payload `05 82` means error 5, instance 2, priority
2. The CRC over SOF and `7d7123420582` is `5f14`. That CRC is checked on the bus, not appended to the Rx payload.
The timestamp is gateway uptime, not wall-clock time.

For the commands the 483 application actually originates, including group
selection, clock daylight handling and their limits, see
[gateway-originated traffic](gateway-traffic.md).
