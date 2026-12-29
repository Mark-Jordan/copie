"""Build the desktop app icon set from the source artwork.

The user-supplied artwork is a wide illustration, not an icon, so the master is
the square crop of it (``pi_robot.png``). This script re-renders that master into
the sizes the desktop shells ask for and packs the Windows ``.ico``.

Usage:
    python scripts/make-app-icon.py [--source <pi_robot.png>]

Requires Pillow. The generated files are committed, so this only needs to run
when the artwork changes.
"""
from __future__ import annotations

import argparse
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
OUT_DIR = ROOT / "assets/app-icon"

# Every size the packaging scripts, desktop entries, and .ico reader use.
PNG_SIZES = (16, 32, 48, 64, 128, 256, 512, 1024)
ICO_SIZES = (16, 32, 48, 64, 128, 256)

# The Linux, macOS, and Windows packaging scripts install this single raster.
PACKAGING_PNG = "icon-1024.png"


def square_master(source: Path) -> Image.Image:
    image = Image.open(source).convert("RGB")
    width, height = image.size
    if width == height:
        return image
    # Center-crop to a square so nothing is stretched when it is scaled.
    side = min(width, height)
    left = (width - side) // 2
    top = (height - side) // 2
    return image.crop((left, top, left + side, top + side))


def render(master: Image.Image, size: int) -> Image.Image:
    # Lanczos keeps the neon edges clean at the small sizes the taskbar uses.
    return master.resize((size, size), Image.LANCZOS)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--source",
        type=Path,
        required=True,
        help="square crop of the source artwork (the 720x720 pi_robot.png)",
    )
    args = parser.parse_args()

    master = square_master(args.source)
    OUT_DIR.mkdir(parents=True, exist_ok=True)

    for size in PNG_SIZES:
        path = OUT_DIR / f"pi-gui-{size}.png"
        render(master, size).save(path, format="PNG", optimize=True)
        print(f"wrote {path.relative_to(ROOT)} ({size}x{size})")

    ico = OUT_DIR / "pi-gui.ico"
    render(master, 256).save(
        ico,
        format="ICO",
        sizes=[(size, size) for size in ICO_SIZES],
    )
    print(f"wrote {ico.relative_to(ROOT)} ({ICO_SIZES})")

    packaging = OUT_DIR / PACKAGING_PNG
    packaging.write_bytes((OUT_DIR / "pi-gui-1024.png").read_bytes())
    print(f"wrote {packaging.relative_to(ROOT)} (copy of pi-gui-1024.png)")


if __name__ == "__main__":
    main()
