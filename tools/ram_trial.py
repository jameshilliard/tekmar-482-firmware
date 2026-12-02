# /// script
# requires-python = ">=3.10"
# dependencies = ["serialx==1.8.1"]
# ///
"""Run a verified SRAM trial from a synchronized ISP session or the installed dev image."""

import argparse
import asyncio
import binascii
from contextlib import asynccontextmanager
from pathlib import Path

from backup import check_part, expect, line, read_page, send, synchronize
from board import echo_test, monitor, panel, probe, request
from check_image import check
from firmware_info import TARGETS_BY_NAME
from port import connect

BASE = 0x40001000


async def start_image(port, image, target):
    check(image, ram=True, target=target)
    image += bytes(-len(image) % 4)
    await check_part(port)
    await send(port, b"K")
    await expect(port, b"0")
    minor, major = int(await line(port)), int(await line(port))
    print(f"ROM version {major}.{minor}; uploading {len(image)} bytes to SRAM", flush=True)
    for offset in range(0, len(image), 4096):
        data = image[offset:offset + 4096]
        addr = BASE + offset
        await send(port, f"W {addr} {len(data)}".encode("ascii"))
        await expect(port, b"0")
        for start in range(0, len(data), 900):
            block = data[start:start + 900]
            for i in range(0, len(block), 45):
                encoded = binascii.b2a_uu(block[i:i + 45], backtick=True)
                await send(port, encoded.rstrip(b"\n"))
            await send(port, str(sum(block)).encode("ascii"))
            await expect(port, b"OK")
        if await read_page(port, addr, len(data)) != data:
            raise RuntimeError("SRAM readback differs; refusing to execute")
    print("SRAM readback verified; starting the image", flush=True)
    await send(port, b"U 23130")  # Required by the ROM for Go.
    await expect(port, b"0")
    await send(port, f"G {BASE} A".encode("ascii"))
    await expect(port, b"0")


@asynccontextmanager
async def trial(path, image, from_app, target):
    check(image, ram=True, target=target.value)
    restarted = False
    try:
        async with connect(path) as port:
            if from_app:
                await request(port, True, target=target)
                await asyncio.sleep(0.1)
                await synchronize(port)
            await start_image(port, image, target.value)
            try:
                await asyncio.sleep(0.1)
                yield port
            finally:
                await request(port, True)
                await asyncio.sleep(0.1)
                await synchronize(port)
                if from_app:
                    await send(port, b"U 23130")
                    await expect(port, b"0")
                    await send(port, b"G 0 A")
                    # The installed app may clear the UART before the ROM reply ends.
                    restarted = True
                    await asyncio.sleep(0.15)
    finally:
        if restarted:
            async with connect(path) as port:
                await request(port, False)


async def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("port")
    parser.add_argument("ram_bin", type=Path)
    parser.add_argument("--board", required=True, choices=TARGETS_BY_NAME, help="verified physical board")
    parser.add_argument("--probe", action="store_true", help="observe receiver inputs before returning to ISP")
    parser.add_argument("--echo-test", action="store_true",
                        help="transmit one no-target read request and verify the echo on each bus")
    parser.add_argument("--panel-test", action="store_true", help="cycle and read back each panel LED")
    parser.add_argument("--check-input", choices=("test", "dip"),
                        help="watch for a physical input test after the SRAM build starts")
    parser.add_argument("--input-timeout", type=int, metavar="SECONDS",
                        help="window for --check-input (default 60 seconds)")
    parser.add_argument("--panel-after", type=int, metavar="SECONDS",
                        help="leave UART idle, then read the bus activity LEDs before any capture")
    parser.add_argument("--frames", type=int, metavar="SECONDS", help="monitor live frames from SRAM")
    parser.add_argument("--diagnostics", action="store_true", help="read receiver drop counts with --frames")
    parser.add_argument("--ack-port", type=int, choices=range(5),
                        help="acknowledge incoming frames on this port during --frames")
    parser.add_argument("--save-capture", type=Path, help="retain raw UART records from --frames")
    parser.add_argument("--tx", nargs=2, metavar=("BUS", "HEX"), help="send one native frame during --frames")
    parser.add_argument("--from-app", action="store_true",
                        help="enter ISP from the installed dev image and return to it after the trial")
    args = parser.parse_args()
    if args.frames is not None and args.frames < 1:
        parser.error("--frames must be positive")
    if args.panel_after is not None and args.panel_after < 1:
        parser.error("--panel-after must be positive")
    if args.input_timeout is not None and (args.input_timeout < 1 or not args.check_input):
        parser.error("--input-timeout must be positive and requires --check-input")
    if (args.diagnostics or args.tx or args.save_capture) and not args.frames:
        parser.error("--diagnostics, --tx and --save-capture require --frames")
    if args.ack_port is not None and (not args.frames or args.tx):
        parser.error("--ack-port requires --frames and cannot be combined with --tx")
    image = args.ram_bin.read_bytes()
    async with trial(args.port, image, args.from_app, TARGETS_BY_NAME[args.board]) as port:
        if args.panel_after:
            await asyncio.sleep(args.panel_after)
            await panel(port)
        if args.panel_test:
            await panel(port, test=True)
        if args.check_input:
            await panel(port, check_input=args.check_input, seconds=args.input_timeout or 60)
        if args.probe:
            await probe(port)
        if args.echo_test:
            await echo_test(port, range(5))
        if args.frames:
            tx = (int(args.tx[0]), bytes.fromhex(args.tx[1])) if args.tx else None
            await monitor(port, args.frames, diagnostics=args.diagnostics, tx=tx,
                          save_capture=args.save_capture, ack_port=args.ack_port)
    print("Trial complete. Flash was not written.")


if __name__ == "__main__":
    asyncio.run(main())
