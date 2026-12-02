"""Attach the common SRAM inspector to a freshly linked application image."""

import argparse
from hashlib import sha256
from pathlib import Path

from firmware_info import INSPECTOR_FOOTER, INSPECTOR_MAGIC, inspection_code


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("application", type=Path)
    parser.add_argument("inspector", type=Path)
    args = parser.parse_args()
    code = args.inspector.read_bytes()
    image = (
        args.application.read_bytes()
        + code
        + INSPECTOR_FOOTER.pack(INSPECTOR_MAGIC, len(code), sha256(code).digest())
    )
    inspection_code(image)
    args.application.write_bytes(image)


if __name__ == "__main__":
    main()
