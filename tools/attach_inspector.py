"""Seal a flash image, optionally embedding the release's common SRAM inspector."""

import argparse
from hashlib import sha256
from pathlib import Path
from struct import pack

from firmware_info import INSPECTOR_MAGIC, inspection_code


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("application", type=Path)
    parser.add_argument("inspector", nargs="?", type=Path)
    args = parser.parse_args()
    code = args.inspector.read_bytes() if args.inspector else b""
    content = args.application.read_bytes() + code + pack("<8sI", INSPECTOR_MAGIC, len(code))
    image = content + sha256(content).digest()
    inspection_code(image, carrier=args.inspector is not None)
    args.application.write_bytes(image)


if __name__ == "__main__":
    main()
