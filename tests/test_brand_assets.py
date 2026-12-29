"""Guard the desktop brand assets without requiring a sibling checkout.

Two marks live here and must not be confused:

* ``assets/icons/jcode.svg`` is the Jcode provider logo drawn inside the UI.
* ``assets/app-icon/`` is the application icon itself, rendered from the
  pi-gui artwork by ``scripts/make-app-icon.py``.
"""
from pathlib import Path
import struct
import unittest
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[1]
SVG = ROOT / "assets/icons/jcode.svg"
ICON_DIR = ROOT / "assets/app-icon"
PNG_SIZES = (16, 32, 48, 64, 128, 256, 512, 1024)
ICO_SIZES = (16, 32, 48, 64, 128, 256)
# The Linux, macOS, and Windows packaging scripts install this one raster.
PACKAGING_PNG = ICON_DIR / "icon-1024.png"
NS = {"svg": "http://www.w3.org/2000/svg"}


def png_dimensions(data: bytes) -> tuple[int, int]:
    assert data[:8] == b"\x89PNG\r\n\x1a\n", "not a PNG"
    return struct.unpack(">II", data[16:24])


def ico_dimensions(data: bytes) -> list[int]:
    reserved, kind, count = struct.unpack("<HHH", data[:6])
    assert (reserved, kind) == (0, 1), "not an ICO"
    sizes = []
    for index in range(count):
        entry = data[6 + index * 16 : 6 + (index + 1) * 16]
        width, height = entry[0], entry[1]
        sizes.append((width or 256, height or 256))
    return sizes


class BrandAssetsTests(unittest.TestCase):
    def test_svg_is_canonical_circle_geometry_not_old_trace(self):
        root = ET.parse(SVG).getroot()
        self.assertEqual(root.attrib["viewBox"], "0 0 512.00 512.00")
        self.assertEqual(len(root.findall(".//svg:circle", NS)), 3344)
        self.assertEqual(root.findall(".//svg:path", NS), [])
        self.assertEqual(root.findall(".//svg:rect", NS), [])

    def test_app_icon_png_set_covers_every_size(self):
        for size in PNG_SIZES:
            path = ICON_DIR / f"pi-gui-{size}.png"
            self.assertTrue(path.is_file(), f"missing {path.name}")
            self.assertEqual(png_dimensions(path.read_bytes()), (size, size), path.name)

    def test_app_icon_ico_carries_every_windows_frame(self):
        sizes = ico_dimensions((ICON_DIR / "pi-gui.ico").read_bytes())
        self.assertEqual(sorted(sizes), [(size, size) for size in ICO_SIZES])

    def test_packaging_png_dimensions(self):
        self.assertEqual(png_dimensions(PACKAGING_PNG.read_bytes()), (1024, 1024))

    def test_packaging_png_matches_the_app_icon_master(self):
        self.assertEqual(
            PACKAGING_PNG.read_bytes(),
            (ICON_DIR / "pi-gui-1024.png").read_bytes(),
            "icon-1024.png is the packaging copy of pi-gui-1024.png",
        )


if __name__ == "__main__":
    unittest.main()
