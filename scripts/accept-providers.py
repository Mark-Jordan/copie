#!/usr/bin/env python3
"""Native Windows acceptance for Settings > Providers.

Launches the real desktop app in an isolated profile with offline fixtures,
seeds a renamed built-in provider plus a custom provider, opens
Settings > Providers, and verifies both the rendered screenshot and the
running app's state dump. The fixture covers the user-visible provider list,
filter, display names, and model counts; the GPUI functional test
`editing_provider_and_model_names_through_the_settings_ui_updates_composer_and_picker`
covers the click/type/save path through the same fields.

Usage: accept-providers.py BINARY OUT_DIR [--timeout SECONDS]
"""
import argparse
import json
import sys
from collections import Counter
from pathlib import Path

from PIL import Image

from windows_screenshots import capture


EXPECTED_STATES = {
    "providers": [
        "sidebar=Settings",
        "providers section=providers",
        "selected=acme-local",
        "filter=Configured",
        "presets=14",
        "configured=[acme-local=Acme Local (2 models), deepseek=My DeepSeek (1 models)]",
    ],
    "providers-catalog": [
        "sidebar=Settings",
        "providers section=providers",
        "selected=openai",
        "filter=All",
        "presets=14",
        "configured=[]",
    ],
}


def verify_state(out_dir: Path, name: str):
    state_path = out_dir / f"{name}.state.txt"
    image_path = out_dir / f"{name}.png"
    if not state_path.is_file():
        raise AssertionError(f"missing state dump: {state_path}")
    if not image_path.is_file():
        raise AssertionError(f"missing screenshot: {image_path}")
    state = state_path.read_text(encoding="utf-8")
    for expected in EXPECTED_STATES[name]:
        if expected not in state:
            raise AssertionError(f"{name}: state is missing {expected!r}:\n{state}")
    image = Image.open(image_path).convert("RGB")
    if image.width < 1200 or image.height < 800:
        raise AssertionError(f"{name}: screenshot is unexpectedly small: {image.size}")
    colors = Counter(image.getdata())
    if len(colors) < 100:
        raise AssertionError(f"{name}: screenshot looks blank: only {len(colors)} colors")
    return {
        "screenshot": str(image_path),
        "size": list(image.size),
        "distinct_colors": len(colors),
        "state": str(state_path),
        "checks": EXPECTED_STATES[name],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("out_dir", type=Path)
    parser.add_argument("--timeout", type=int, default=120)
    args = parser.parse_args()
    if sys.platform != "win32":
        raise SystemExit("accept-providers.py uses the native Windows offline screenshot harness")
    out_dir = args.out_dir.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    binary = args.binary.resolve(strict=True)
    evidence = {}
    for name in EXPECTED_STATES:
        capture(name, binary, out_dir, args.timeout)
        evidence[name] = verify_state(out_dir, name)
    (out_dir / "acceptance.json").write_text(json.dumps(evidence, indent=2) + "\n", encoding="utf-8")
    print("Providers acceptance passed: " + json.dumps(evidence, ensure_ascii=False))


if __name__ == "__main__":
    main()
