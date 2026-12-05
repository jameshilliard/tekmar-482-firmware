# /// script
# requires-python = ">=3.10"
# dependencies = ["unicorn==2.1.4"]
# ///
"""Run the packaged ARM inspector against synthetic flash and distinct ROM vectors."""

import hashlib
import struct
import sys
from pathlib import Path

from unicorn import UC_ARCH_ARM, UC_HOOK_CODE, UC_MODE_ARM, UC_PROT_READ, Uc
from unicorn.arm_const import UC_ARM_REG_R0

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
from firmware_info import inspection_code

SIZE = 256 * 1024
FLASH = bytes((i * 29 + (i >> 8)) % 256 for i in range(SIZE))
JOB = struct.Struct("<4sI16s4sI16s32s64s")


def run(code, command, length, *, remap=True):
    cpu = Uc(UC_ARCH_ARM, UC_MODE_ARM)
    cpu.mem_map(0, SIZE, UC_PROT_READ)
    cpu.mem_write(0, b"\xa5" * 64 + FLASH[64:])
    cpu.mem_map(0x40000000, 32768)
    cpu.mem_write(0x40001000, code)
    nonce = bytes(range(16))
    cpu.mem_write(0x40004000, JOB.pack(command, length, nonce, b"", 0, b"", b"", b""))
    map_value = 0

    def write_map(uc, offset, size, value, _):
        nonlocal map_value
        assert (offset, size, value) == (0x40, 4, 1)
        if remap:
            map_value = value
            uc.mem_write(0, FLASH[:64])

    def read_map(uc, offset, size, _):
        assert (offset, size) == (0x40, 4)
        return map_value

    cpu.mmio_map(0xE01FC000, 4096, read_map, None, write_map, None)
    cpu.mem_map(0x7FFFF000, 4096)
    returned = False

    def iap(uc, address, size, _):
        nonlocal returned
        assert uc.mem_read(uc.reg_read(UC_ARM_REG_R0), 4) == struct.pack("<I", 57)
        returned = True
        uc.emu_stop()

    cpu.hook_add(UC_HOOK_CODE, iap, begin=0x7FFFFFF0, end=0x7FFFFFF0)
    cpu.emu_start(0x40001000, 0, timeout=10_000_000)
    assert returned, "inspector failed to return to ROM ISP"
    op, n, cookie, done, hashed, echoed, digest, vectors = JOB.unpack(
        cpu.mem_read(0x40004000, JOB.size)
    )
    assert (op, n, cookie) == (command, length, nonce)
    if (
        remap
        and 64 <= length <= SIZE
        and (op == b"HASH" or (op == b"DUMP" and length == SIZE))
    ):
        assert (done, hashed, echoed, digest) == (
            b"DONE",
            n,
            nonce,
            hashlib.sha256(FLASH[:n]).digest(),
        )
        assert vectors == (FLASH[:64] if op == b"DUMP" else bytes(64))
    else:
        assert (done, hashed, echoed, digest, vectors) == (
            bytes(4),
            0,
            bytes(16),
            bytes(32),
            bytes(64),
        )


if __name__ == "__main__":
    images = [Path(name) for name in sys.argv[1:]]
    inspectors = [inspection_code(p.read_bytes(), carrier=p.stem == "482-early") for p in images]
    (code,) = filter(None, inspectors)
    for length in (63, 64, 119, 120, 129, 0x8468, SIZE, SIZE + 1):
        run(code, b"HASH", length)
    run(code, b"DUMP", SIZE)
    run(code, b"DUMP", 128)
    run(code, b"NOPE", SIZE)
    run(code, b"HASH", SIZE, remap=False)
    print(
        f"{len(code)}-byte inspector: physical hashes, dump vectors, bounds, remap failure and ROM return OK"
    )
