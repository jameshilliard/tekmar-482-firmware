# /// script
# requires-python = ">=3.10"
# dependencies = ["unicorn==2.1.4"]
# ///
"""Run the 485 SRAM image with only its UART and clock hardware available."""

import struct
import sys
from collections import deque
from pathlib import Path

from unicorn import UC_ARCH_ARM, UC_HOOK_CODE, UC_HOOK_MEM_WRITE, UC_MODE_ARM, Uc
from unicorn.arm_const import UC_ARM_REG_R0

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
from check_image import check
from frames import Decoder, encode


def rpc(service, method, body=b""):
    return struct.pack("<BI", service, method) + body


def run(image):
    check(image, ram=True, target=(485, 1))
    cpu = Uc(UC_ARCH_ARM, UC_MODE_ARM)
    for address, size in ((0x40000000, 0x8000), (0x7FD00000, 0x2000),
                          (0x7FFFF000, 0x1000), (0xE01FC000, 0x1000), (0xE002C000, 0x1000)):
        cpu.mem_map(address, size)
    base = 0x40001000
    cpu.mem_write(base, image)
    cpu.mem_write(0xE01FC088, struct.pack("<I", 1 << 10))
    cpu.mem_write(0xE002C000, struct.pack("<I", 0x76543210))

    def mux_write(uc, access, address, size, value, _):
        assert (address, size, value) == (0xE002C000, 4, 0x76543215)

    cpu.hook_add(UC_HOOK_MEM_WRITE, mux_write, begin=0xE002C000, end=0xE002CFFF)
    rx, tx, expected = deque(), bytearray(), []

    def exchange(method, body, response, *, service=1, response_method=None):
        rx.extend(encode(6, rpc(service, method, body)))
        expected.append((6, rpc(service + 3, method if response_method is None else response_method, response)))

    exchange(0x1002, b"", b"\x01")
    exchange(0x18F, b"", b"\x03\x00")
    for size in (47, 53):
        body = bytes((0, 1, 0, 0, 0, 0, 0, 0, 0, size - 10)) + bytes(size - 10)
        rx.extend(encode(1, body, literal_header=True))
    rx.extend(encode(2, bytes(1)))
    rx.extend(encode(6, rpc(2, 0x1003, b"\x01")))
    damaged = bytearray(encode(6, rpc(1, 0x1002)))
    damaged[-2] ^= 1
    rx.extend(damaged)
    for size in (47, 53, 202):
        exchange(0x725, bytes(size - 5), b"", response_method=0)
    exchange(0x1003, b"", b"\xff")
    exchange(0x187, b"", b"\x00\x00")
    exchange(0x1000, b"\x02", b"\x02\xff")
    exchange(0x544BF004, b"", image[0x100:0x134])
    exchange(0x1001, b"", b"\xff")
    exchange(0x544BF001, b"", b"\x07\x00\x00\x02")
    exchange(0x544BF005, b"", b"", service=0)

    lcr = dll = dlm = tx_busy = 0
    handed_off = False

    def read(uc, offset, size, _):
        nonlocal tx_busy
        if offset == 0x14:
            if tx_busy:
                tx_busy -= 1
            return (1 if rx else 0) | (0 if tx_busy else 0x60)
        if offset == 0 and not lcr & 0x80:
            assert (dll, dlm, lcr) == (57, 1, 3)
            return rx.popleft()
        raise AssertionError(f"unexpected UART read: {offset:#x}")

    def write(uc, offset, size, value, _):
        nonlocal lcr, dll, dlm, tx_busy
        if offset == 0x0C:
            lcr = value
        elif offset == 0 and lcr & 0x80:
            dll = value
        elif offset == 4 and lcr & 0x80:
            dlm = value
        elif offset == 0:
            tx.append(value)
            tx_busy = 8
        else:
            assert offset in (4, 8, 0x28, 0x30)

    cpu.mmio_map(0xE000C000, 0x1000, read, None, write, None)

    def iap(uc, address, size, _):
        nonlocal handed_off
        assert uc.mem_read(uc.reg_read(UC_ARM_REG_R0), 4) == struct.pack("<I", 57)
        assert uc.mem_read(0xE01FC080, 4) == bytes(4)
        assert not tx_busy and not rx
        assert list(Decoder().feed(tx)) == expected
        handed_off = True
        uc.emu_stop()

    cpu.hook_add(UC_HOOK_CODE, iap, begin=0x7FFFFFF0, end=0x7FFFFFF0)
    cpu.emu_start(base, 0x7FFFFFFC, count=10_000_000)
    assert handed_off, "trial did not drain the UART and return to ROM"
    print("485 SRAM: interleaved 485/482 at 9600, reserved lengths, CRC rejection, "
          "ordered replies and drained ROM handoff; no tN4 or GPIO access")


if __name__ == "__main__":
    run(Path(sys.argv[1]).read_bytes())
