# pi-gui app icon

The application icon is rendered from the user-supplied pi artwork (the 720x720
square crop of it, robot + "Pi" mark on the dark navy background). It is
artwork, not vector, so the committed PNG set is the source of truth.

| File | Purpose |
| --- | --- |
| `pi-gui-16.png` … `pi-gui-1024.png` | Square PNG set: 16, 32, 48, 64, 128, 256, 512, 1024 |
| `pi-gui.ico` | Windows resource, frames 16/32/48/64/128/256, embedded by `packaging/windows/pi-gui.rc` |
| `icon-1024.png` | Byte copy of `pi-gui-1024.png`, the single raster the packaging scripts install |

`../icons/jcode.svg` is unrelated to this file set: it is the Jcode *provider*
logo drawn inside the UI, and its geometry is guarded separately by
`tests/test_brand_assets.py`.

To regenerate the whole set after the artwork changes (requires Pillow):

```sh
python scripts/make-app-icon.py --source <path/to/pi_robot.png>
python -m unittest discover -s tests -p test_brand_assets.py
```

Windows takes its Explorer, taskbar, alt-tab, and titlebar icon from the icon
resource compiled by `build.rs`; GPUI's Windows backend loads resource id 1,
which is what `packaging/windows/pi-gui.rc` declares. Linux, FreeBSD, and macOS
packaging copy `icon-1024.png` (`jcode.png` / `Jcode.png` / `icon.iconset`).
