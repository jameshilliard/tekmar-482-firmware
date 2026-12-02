"""Link-only checks of the board's panic policy. Never access a device."""

import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[1]
SENTINEL = "undefined symbol: ERROR_tekmar_tn4_firmware_contains_a_reachable_panic"


def rejected(command: list[str], diagnostic: str) -> None:
    result = subprocess.run(command, cwd=ROOT, capture_output=True, text=True)
    if result.returncode == 0 or diagnostic not in result.stderr:
        raise SystemExit(f"expected build failure: {diagnostic}\n{result.stderr}")


def main() -> None:
    with TemporaryDirectory() as directory:
        # Use the real package, lockfile and linker script. Only add a scratch
        # example, so the deliberately broken binary is never a project target.
        stage = Path(directory)
        for name in ("Cargo.toml", "Cargo.lock", "src", "build.rs", "link.x"):
            (stage / name).symlink_to(ROOT / name)
        (stage / "examples").mkdir()
        (stage / "examples/panic_link.rs").symlink_to(ROOT / "tests/fixtures/panic_link.rs")
        cargo = [
            "cargo", "rustc", "--locked", "--manifest-path", str(stage / "Cargo.toml"),
            "--target", "thumbv4t-none-eabi", "--target-dir", str(stage / "target"),
            "-Zbuild-std=core",
        ]
        for profile in ("dev", "release"):
            for layout, features in (("flash", []), ("SRAM", ["--features", "ram-trial"])):
                link = [
                    *cargo, "--example", "panic_link", "--profile", profile, *features,
                    "--", "--check-cfg=cfg(without_guard)",
                ]
                subprocess.run(link, cwd=ROOT, check=True)
                rejected([*link, "-C", "link-arg=--undefined=panic_link_control"], SENTINEL)
                rejected([*link, "--cfg", "without_guard"], "missing target panic guard")
                print(f"{profile} {layout}: clean link passed; panic and substitute handler rejected")
        rejected(
            [*cargo, "--lib", "--", "-Zunstable-options", "-Cpanic=immediate-abort"],
            "target firmware cannot use immediate-abort",
        )


if __name__ == "__main__":
    main()
