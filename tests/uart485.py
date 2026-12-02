# /// script
# requires-python = ">=3.10"
# dependencies = ["unicorn==2.1.4"]
# ///
"""Boot the 485 management image from its actual link address at both UART rates."""

import argparse
import struct
import sys
from collections import deque
from pathlib import Path

from unicorn import (UC_ARCH_ARM, UC_HOOK_CODE, UC_HOOK_MEM_WRITE, UC_MODE_ARM,
                     UC_PROT_EXEC, UC_PROT_READ, Uc)
from unicorn.arm_const import UC_ARM_REG_R0

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
from check_image import check
from frames import Decoder, encode


def rpc(service, method, body=b""):
    return struct.pack("<BI", service, method) + body


def run(image, *, ram, fast):
    check(image, ram=ram, target=(485, 1))
    cpu = Uc(UC_ARCH_ARM, UC_MODE_ARM)
    for address, size in ((0x40000000, 0x8000), (0x7FD00000, 0x2000),
                          (0x7FFFF000, 0x1000), (0xE01FC000, 0x1000), (0xE002C000, 0x1000)):
        cpu.mem_map(address, size)
    base = 0x40001000 if ram else 0
    if not ram:
        cpu.mem_map(0, 0x10000, UC_PROT_READ | UC_PROT_EXEC)
    cpu.mem_write(0x7FD00000, b"\xa5" * 8192)
    cpu.mem_write(base, image)
    cpu.mem_write(0xE01FC088, struct.pack("<I", 1 << 10))
    cpu.mem_write(0xE002C000, struct.pack("<I", 0x76543210))
    cpu.mem_write(0xE01FC1A0, struct.pack("<I", int(fast)))

    def mux_write(uc, access, address, size, value, _):
        assert (address, size, value) == (0xE002C000, 4, 0x76543215)

    cpu.hook_add(UC_HOOK_MEM_WRITE, mux_write, begin=0xE002C000, end=0xE002CFFF)
    stream, tx, expected = bytearray(), bytearray(), []

    def exchange(method, body, response, *, service=1, response_method=None):
        stream.extend(encode(6, rpc(service, method, body)))
        expected.append((6, rpc(service + 3, method if response_method is None else response_method, response)))

    exchange(0x1002, b"", b"\x01")
    exchange(0x18F, b"", b"\x03\x00")
    for size in (47, 53):
        body = bytes((0, 1, 0, 0, 0, 0, 0, 0, 0, size - 10)) + bytes(size - 10)
        stream.extend(encode(1, body, literal_header=True))
    stream.extend(encode(2, bytes(1)))
    stream.extend(encode(6, rpc(2, 0x1003, b"\x01")))
    damaged = bytearray(encode(6, rpc(1, 0x1002)))
    damaged[-2] ^= 1
    stream.extend(damaged)
    for size in (47, 53, 202):
        exchange(0x725, bytes(size - 5), b"", response_method=0)
    exchange(0x1003, b"", b"\xff")
    exchange(0x187, b"", b"\x00\x00")
    exchange(0x1000, b"\x02", b"\x02\xff")
    exchange(0x544BF004, b"", image[0x100:0x134])
    exchange(0x1001, b"", b"\xff")
    exchange(0x544BF001, b"", b"\x07\x00\x00\x02")
    exchange(0x544BF005, b"", b"", service=0)

    rx = deque()
    lcr = dll = dlm = tx_busy = acr = 0
    now = armed_at = measured_at = 0
    phase = "quiet"
    handed_off = False
    reached_baud = 16 if fast else 313
    mask = initial_mask = 0xA5000002
    pin_reads = 0
    timer = {0x3C: 0xA59}

    def timer_read(uc, offset, size, _):
        nonlocal phase, now, measured_at, acr, dll, dlm
        if offset == 0x3C:
            return timer[offset]
        assert offset == 8 and timer[4] == 1 and timer[0x0C] == 47
        assert timer[0x3C] == 9  # Neither chance matches nor pin remux may drive an output.
        now += 128
        if phase == "quiet" and now >= 100_000:
            assert not armed_at, "silence alone must never start autobaud"
            if fast:
                # A wrong-rate request was undecodable. No dedicated wake command.
                assert (dlm << 8 | dll) == 313
                rx.append(0)
                phase = "noise"
            else:
                rx.extend(stream)
                phase = "traffic"
        elif phase == "measure" and now - armed_at >= 800_000:
            # Hardware measures the two low SOF bits. Only part of this frame survived.
            acr, dll, dlm = 0, 33, 0
            rx.extend(b"\x06\x35")
            phase, measured_at = "candidate", now
        elif phase == "candidate" and now - measured_at >= 900_000:
            assert (dlm << 8 | dll) == reached_baud
            assert not tx, "partial measurement frame must not generate a reply"
            # A valid literal-header 485 frame must also confirm the new rate.
            native = bytes([0, 1, 0, 0, 0, 0, 0, 0, 0, 37]) + bytes(37)
            rx.extend(encode(1, native, literal_header=True))
            rx.extend(stream)
            phase = "traffic"
        return now

    def timer_write(uc, offset, size, value, _):
        assert offset in (4, 0x0C, 0x14, 0x28, 0x3C, 0x70)
        if offset == 0x3C:
            assert value == 9 and timer[4] == 2
        if offset in (0x14, 0x28, 0x70):
            assert not value  # No external counter, match output or capture.
        timer[offset] = value

    def pin_read(uc, offset, size, _):
        nonlocal pin_reads
        if fast and offset == 0x10:
            return mask
        assert offset == (0x14 if fast else 0)
        assert not fast or not mask & 2
        pin_reads += 1
        return 0 if phase == "noise" and rx else 2

    def pin_write(uc, offset, size, value, _):
        nonlocal mask
        assert fast and offset == 0x10 and value in (initial_mask, initial_mask & ~2)
        mask = value

    cpu.mmio_map(0xE0004000, 0x1000, timer_read, None, timer_write, None)
    cpu.mmio_map(0x3FFFC000 if fast else 0xE0028000, 0x1000, pin_read, None, pin_write, None)

    def read(uc, offset, size, _):
        nonlocal tx_busy
        if offset == 0x14:
            if tx_busy:
                tx_busy -= 1
            noisy = phase == "noise" and rx
            return (1 if rx else 0) | (8 if noisy else 0) | (0 if tx_busy else 0x60)
        if offset == 0x20:
            return acr
        if lcr & 0x80 and offset in (0, 4):
            return dll if not offset else dlm
        if offset == 0 and not lcr & 0x80:
            assert lcr == 3
            if phase == "traffic":
                assert (dlm << 8 | dll) == reached_baud
            return rx.popleft()
        raise AssertionError(f"unexpected UART read: {offset:#x}")

    def write(uc, offset, size, value, _):
        nonlocal lcr, dll, dlm, tx_busy, phase, armed_at, acr
        if offset == 0x0C:
            lcr = value
        elif offset == 0 and lcr & 0x80:
            dll = value
        elif offset == 4 and lcr & 0x80:
            dlm = value
        elif offset == 0:
            assert phase == "traffic" and (dlm << 8 | dll) == reached_baud
            tx.append(value)
            tx_busy = 8
        elif offset == 0x20:
            acr = value & 7
            if acr:
                assert acr == 7 and phase == "noise" and now >= 116_000 and not rx
                phase, armed_at = "measure", now
        else:
            assert offset in (4, 8, 0x28, 0x30)

    cpu.mmio_map(0xE000C000, 0x1000, read, None, write, None)

    def iap(uc, address, size, _):
        nonlocal handed_off
        assert uc.mem_read(uc.reg_read(UC_ARM_REG_R0), 4) == struct.pack("<I", 57)
        assert uc.mem_read(0xE01FC080, 4) == bytes(4)
        assert not tx_busy and not rx
        assert mask == initial_mask and timer[4] == 0 and pin_reads
        assert bool(armed_at) == fast
        assert list(Decoder().feed(tx)) == expected
        handed_off = True
        uc.emu_stop()

    cpu.hook_add(UC_HOOK_CODE, iap, begin=0x7FFFFFF0, end=0x7FFFFFF0)
    cpu.emu_start(base, 0x7FFFFFFC, count=10_000_000)
    assert handed_off, "trial did not drain the UART and return to ROM"
    print(f"485 {'SRAM' if ram else 'flash'}: mixed 485/482 at {187500 if fast else 9600}, "
          "ordered replies, drained ROM handoff, no tN4 or panel output")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ram", action="store_true", help="expect SRAM vectors instead of flash vectors")
    parser.add_argument("image", type=Path)
    args = parser.parse_args()
    image = args.image.read_bytes()
    for fast in (False, True):
        run(image, ram=args.ram, fast=fast)
