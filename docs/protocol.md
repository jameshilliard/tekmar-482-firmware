# How the gateway protocol fits together

There are two links, not one end-to-end serial protocol. A host talks to
the **gateway** over UART (optionally carried over transparent TCP). The
gateway exchanges **native tN4 frames** with equipment on a field bus.

```text
Host application     -- UART: TPCK records -->    Gateway
                                                     |
                                           physical field port
                                                     |
                                   tN4 frames to/from a device
```

## Start with the operation

In **Normal mode**, a host can request a gateway value or subscribe to
reports. The custom firmware can also request a specific device block
and return the replying peer's actual frame without leaving Normal mode.
Monitoring does not require taking over the bus. In **Raw mode** the
host selects the port and interprets native frames directly. Raw is useful
for implementing a native exchange; it is not a second device address scheme.

| Question | Reference |
| --- | --- |
| What does a Normal request mean? Is this value cached or read from a peer? | [Normal operations, inventory and live readings](normal-mode.md) |
| Which devices, reports, schedules and status values does native tN4 describe? | [Native application messages](tn4-frames.md#decoded-message-ids) and [addressed settings](tn4-blocks.md) |
| Which commands and broadcasts have actually been observed or defined? | [Gateway-originated operations](gateway-traffic.md) |
| What bytes go over the host serial connection? | [TPCK envelope](tpck-bridge.md#envelope), [Normal read transactions](tpck-bridge.md#addressed-normal-reads), [Raw records](tpck-bridge.md#raw-records), [485 host dialect](485-uart.md#uart-dialects) |
| What constitutes a valid frame or ACK on the equipment wire? | [Field-bus framing, arbitration and CRC](tn4-link.md) and [board interfaces](interfaces.md) |
| What remains unmapped or disputed? | [Known protocol unknowns](protocol-unknowns.md), grouped by layer, with the evidence needed to resolve them |

## Follow a floor-limit read

1. **Application:** request the maximum floor temperature table for one
   thermostat. The product catalog is a hint to try the read, not evidence
   that the device implements every slot.
2. **Host interface:** a Normal block read selects a physical port, native
   subnet, node and block. Admission by the gateway is not a device reply.
   The host method ID belongs to the UART protocol.
3. **Field bus:** the gateway sends native message `2D7` (BlockRequest)
   for block `0057`. The node is selected in the request payload; the
   reply's header identifies its source. A link ACK does not confirm a value.
4. **Device data:** a matching `2E7` (BlockReport) with synthetic payload
   `57 00 11 28 32` reports the wake and away slots only: 68 and 77
   degrees Fahrenheit. The other slots are absent, not zero. See the
   [block mask rules](tn4-frames.md#block-reports).
5. **Back at the host:** the gateway forwards the native frame with its
   port and capture timestamp. Neither field came from the thermostat.
   The bus CRC and the UART checksum protect different links.

## Reading the evidence

An ID can be named even when its payload is unknown. The reference distinguishes
literal names in vendor sources or image data, layouts confirmed by code or
traffic, and descriptive names inferred from behavior. Analyst-assigned
decompiler symbols are not vendor names. Unknown values and trailing bytes
remain observable; neither a catalog entry nor successful parsing proves a
device accepts writes.
