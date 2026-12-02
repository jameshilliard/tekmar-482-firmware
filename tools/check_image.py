"""Check the LPC2146 boot contract on the exact bytes used to make the HEX."""

import argparse
import os
import struct
from pathlib import Path

from firmware_info import FIRMWARE_INFO, FIRMWARE_INFO_OFFSET, TARGETS_BY_NAME, FirmwareInfo, FirmwareTarget

UART_TRIAL_485 = (485, 1)


def check(image: bytes, ram: bool = False, *, target: tuple[int, int], revision: str | None = None) -> None:
    base, capacity = (0x40001000, 0x6000) if ram else (0, 0x10000)
    if not 0x200 < len(image) <= capacity:
        raise ValueError("image outside the intended memory region")
    info = FirmwareInfo.decode(image[FIRMWARE_INFO_OFFSET:FIRMWARE_INFO_OFFSET + FIRMWARE_INFO.size])
    if not (ram and target == UART_TRIAL_485):
        FirmwareTarget(target)
    if info.target != target or (
        revision is not None and (info.revision or "unversioned") != revision
    ):
        raise ValueError("image does not match the expected hardware target and build revision")
    vectors = struct.unpack_from("<8I", image)
    if sum(vectors) & 0xFFFFFFFF:
        raise ValueError("invalid LPC2146 vector checksum")
    if image[0x1FC:0x200] != bytes.fromhex("ff ff ff ff"):
        raise ValueError("expected an erased code read protection word")
    if any(v != 0xE59FF018 for i, v in enumerate(vectors) if i != 5):
        raise ValueError("unexpected ARM7 vector instruction")
    for entry in struct.unpack_from("<8I", image, 0x20):
        if entry % 4 or not base + 0x200 <= entry < base + len(image):
            raise ValueError(f"vector points outside ARM code: {entry:#x}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--ram", action="store_true")
    targets = {s: t.value for s, t in TARGETS_BY_NAME.items()}
    targets["485-uart-trial"] = UART_TRIAL_485
    parser.add_argument("--board", required=True, choices=targets)
    parser.add_argument("image", type=Path)
    args = parser.parse_args()
    image = args.image.read_bytes()
    check(image, args.ram, target=targets[args.board], revision=os.getenv("TEKMAR_BUILD_REVISION", "unversioned"))
    print(f"{args.board}: {len(image)} bytes; identity, vectors, protection word and image bounds OK")
