#!/usr/bin/env python3
"""Verify clicking a bash tool row expands its command and result via X11.

Uses screenshot.py's real application fixture and isolation, without opening or
controlling the user's desktop. Pass an unused output PNG path. The current
binary must already be built.
"""
from pathlib import Path
import subprocess
import sys
import time

from PIL import Image, ImageChops
import screenshot


BG = (28, 26, 24)


def verify(output, env, root, run):
    before = Image.open(output).convert("RGB")
    crop = (280, 60, 1420, 1490)

    def changed_pixels(image):
        return sum(count for count, color in
                   image.getcolors(maxcolors=image.width * image.height)
                   if color != (0, 0, 0))

    def click(y, x=450):
        run(["xdotool", "mousemove", str(x), str(y)], env=env, cwd=root,
            check=True, timeout=10)
        time.sleep(0.15)
        run(["xdotool", "click", "1"], env=env, cwd=root, check=True, timeout=10)
        time.sleep(0.15)
        run(["xdotool", "mousemove", "100", "100"], env=env, cwd=root,
            check=True, timeout=10)

    def capture(suffix):
        path = output.with_name(output.stem + suffix + ".png")
        time.sleep(0.5)
        run(["import", "-window", "root", "png:" + str(path)],
            env=env, cwd=root, check=True, timeout=15)
        return Image.open(path).convert("RGB")

    def status_centers(image):
        rows = []
        for y in range(100, image.height - 180):
            count = sum(
                1 for x in range(176, 200)
                if max(image.getpixel((x, y))) - min(image.getpixel((x, y))) > 15
            )
            if count >= 2:
                rows.append(y)
        clusters = []
        for y in rows:
            if clusters and y <= clusters[-1][-1] + 2:
                clusters[-1].append(y)
            else:
                clusters.append([y])
        return [sum(cluster) // len(cluster) for cluster in clusters if len(cluster) >= 4]

    centers = status_centers(before)
    assert len(centers) >= 2, f"bash status glyphs did not paint: {centers}"
    running_y, finished_y = centers[-2], centers[-1]

    def expand(y, suffix):
        click(y)
        expanded = capture(suffix)
        changed = changed_pixels(ImageChops.difference(
            before.crop(crop), expanded.crop(crop)))
        assert changed > 500, f"clicking the bash row at y={y} did not reveal details"
        detail_box = (185, y + 12, 700, y + 150)
        detail_changed = changed_pixels(ImageChops.difference(
            before.crop(detail_box), expanded.crop(detail_box)))
        assert detail_changed > 500, "expanded detail did not paint below the bash header"
        return expanded

    def detail_height(image, top, bottom):
        rows = [y for y in range(top, bottom)
                if any(image.getpixel((x, y)) != BG for x in range(185, 700))]
        assert rows, "expanded bash detail text did not paint"
        return rows[-1] - rows[0] + 1

    def next_center(image, above):
        return next(c for c in status_centers(image) if c > above + 20)

    running_expanded = expand(running_y, "-running-expanded")
    running_height = detail_height(
        running_expanded, running_y + 10,
        next_center(running_expanded, running_y) - 10)
    click(running_y)
    running_collapsed = capture("-running-collapsed")
    running_detail_box = (185, running_y + 12, 700, running_y + 150)
    assert changed_pixels(ImageChops.difference(
        before.crop(running_detail_box),
        running_collapsed.crop(running_detail_box))) == 0, (
        "second click on the running bash row did not remove the detail")

    finished_expanded = expand(finished_y, "-finished-expanded")
    finished_height = detail_height(
        finished_expanded, finished_y + 10, finished_expanded.height - 180)
    assert finished_height > running_height + 10, (
        "running bash detail must hide the result while finished detail shows it")
    click(finished_y)
    finished_collapsed = capture("-finished-collapsed")
    finished_detail_box = (185, finished_y + 12, 700, finished_y + 150)
    assert changed_pixels(ImageChops.difference(
        before.crop(finished_detail_box),
        finished_collapsed.crop(finished_detail_box))) == 0, (
        "second click on the finished bash row did not remove the detail")

    print(f"Bash row acceptance passed: running row at y={running_y} "
          f"(card {running_height}px), finished row at y={finished_y} "
          f"(card {finished_height}px); header clicks expand and restore exactly.")


def main():
    if len(sys.argv) != 2:
        raise SystemExit("usage: accept-bash-row.py OUTPUT.png")
    output = Path(sys.argv[1]).resolve()
    original_run = subprocess.run
    checked = False

    def capture_and_verify(command, *args, **kwargs):
        nonlocal checked
        result = original_run(command, *args, **kwargs)
        if not checked and command == ["import", "-window", "root", "png:" + str(output)]:
            checked = True
            verify(output, kwargs["env"], kwargs["cwd"], original_run)
        return result

    subprocess.run = capture_and_verify
    try:
        sys.argv = ["screenshot.py", str(output), "--no-build",
                    "--size", "1440x1600", "--transcript", "bash-row"]
        screenshot.main()
        assert checked, "screenshot capture hook did not run"
    finally:
        subprocess.run = original_run


if __name__ == "__main__":
    main()
