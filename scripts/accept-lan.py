#!/usr/bin/env python3
"""Accept LAN access through the real copie binary.

Settings -> LAN access has two halves: the gateway (a local listener speaking
HTTP and WebSocket) and the desktop switch that owns it. The gateway's pairing,
sidebar, sandbox and refusal paths are covered by `cargo test -p
copie-desktop-lan`. This script covers the half a unit test cannot: the real
Windows application, started from an isolated profile whose configuration
already enables LAN access, must actually listen on the configured port.

It asserts, against that live process:

* `GET /health` answers `ok` on the configured port;
* `GET /` serves the phone page;
* `GET /api/sidebar` refuses an unpaired request with 401;
* the pairing form rejects an unknown code without leaking a token;
* the port is closed again once the application exits.

Usage: python scripts/accept-lan.py target/debug/copie.exe target/lan-acceptance
"""
import argparse
import json
import os
import socket
import subprocess
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

# Not the shipped default, so a running development instance cannot answer for
# this test and the run also proves the configured port is honoured.
PORT = 27161


def http(port, path, method="GET", body=None):
    request = urllib.request.Request(
        f"http://127.0.0.1:{port}{path}",
        method=method,
        data=None if body is None else json.dumps(body).encode(),
        headers={"Content-Type": "application/json"},
    )
    try:
        with urllib.request.urlopen(request, timeout=5) as response:
            return response.status, response.read()
    except urllib.error.HTTPError as error:
        return error.code, error.read()


def port_open(port):
    with socket.socket() as probe:
        probe.settimeout(0.5)
        return probe.connect_ex(("127.0.0.1", port)) == 0


def wait_for_health(port, deadline):
    while time.monotonic() < deadline:
        try:
            status, body = http(port, "/health")
            if status == 200 and body.strip() == b"ok":
                return True
        except OSError:
            pass
        time.sleep(0.25)
    return False


def activations(log):
    """How many UI generations the host has activated so far."""
    if not log.exists():
        return 0
    return log.read_text(encoding="utf-8", errors="replace").count("activated UI generation")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("out_dir", type=Path)
    parser.add_argument("--timeout", type=float, default=90.0)
    parser.add_argument(
        "--reload",
        action="store_true",
        help="also rebuild and hot reload the UI, then re-check the gateway",
    )
    parser.add_argument("--reload-timeout", type=float, default=300.0)
    args = parser.parse_args()

    binary = args.binary.resolve(strict=True)
    out_dir = args.out_dir.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    report = {"binary": str(binary), "checks": [], "failed": []}

    def check(name, passed, detail=""):
        report["checks"].append({"check": name, "passed": bool(passed), "detail": str(detail)})
        if not passed:
            report["failed"].append(name)
        print(f"{'PASS' if passed else 'FAIL'} {name} {detail}")

    if port_open(PORT):
        check("the acceptance port starts free", False, f"port {PORT} is already in use")
        (out_dir / "report.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
        return 1

    with tempfile.TemporaryDirectory(prefix="copie-lan-accept-") as temporary:
        root = Path(temporary)
        for sub in ("home", "appdata", "localappdata", "jcode", "temp"):
            (root / sub).mkdir()
        config = root / "desktop.toml"
        config.write_text(
            "[appearance]\nlayout_mode = \"folder_tabs\"\n"
            "[lan]\nenabled = true\nport = %d\ndevices = []\n" % PORT,
            encoding="utf-8",
        )
        env = {
            key: os.environ[key]
            for key in (
                "SystemRoot",
                "SystemDrive",
                "WINDIR",
                "PATH",
                "PATHEXT",
                "COMSPEC",
                "NUMBER_OF_PROCESSORS",
                "PROCESSOR_ARCHITECTURE",
                # A rebuild spawned by the app runs cargo with this profile, and
                # an empty cargo home would fetch the registry from scratch.
                "CARGO_HOME",
                "RUSTUP_HOME",
                "RUSTUP_TOOLCHAIN",
                "CARGO",
                "RUSTC",
                "CARGO_TARGET_DIR",
            )
            if key in os.environ
        }
        env.update(
            {
                "USERPROFILE": str(root / "home"),
                "HOME": str(root / "home"),
                "APPDATA": str(root / "appdata"),
                "LOCALAPPDATA": str(root / "localappdata"),
                "TEMP": str(root / "temp"),
                "TMP": str(root / "temp"),
                "JCODE_HOME": str(root / "jcode"),
                "JCODE_DESKTOP_SCREENSHOT": "1",
                "JCODE_DESKTOP_STATE": str(root / "state"),
                "JCODE_DESKTOP_CONFIG": str(config),
                "JCODE_DESKTOP_SCREENSHOT_PANELS": "1",
                "JCODE_DESKTOP_SCREENSHOT_TRANSCRIPT": "all",
                "RUST_BACKTRACE": "1",
            }
        )
        if args.reload:
            # Offline screenshot mode disables hot reload by default. Pointing
            # at the plugin explicitly keeps the fixture window while letting
            # the rebuild-and-reload action run. A rebuild spawns the rustup
            # shims, so they must find the real toolchain homes instead of
            # bootstrapping one inside the isolated profile.
            env["JCODE_DESKTOP_UI"] = str(binary.parent / "copie_desktop_ui.dll")
            real_home = Path(os.environ.get("USERPROFILE") or os.environ.get("HOME") or Path.home())
            env.setdefault("RUSTUP_HOME", str(real_home / ".rustup"))
            env.setdefault("CARGO_HOME", str(real_home / ".cargo"))
        log_path = out_dir / "copie.log"
        # The app redirects its diagnostics into the isolated profile, so a
        # reload report and a failed build both land there, not on stdout.
        diagnostics_log = root / "home" / ".copie" / "copie.log"
        with log_path.open("w") as log:
            app = subprocess.Popen(
                [str(binary)], env=env, cwd=root, stdout=log, stderr=subprocess.STDOUT
            )
            try:
                listening = wait_for_health(PORT, time.monotonic() + args.timeout)
                check("the real app listens on the configured LAN port", listening, PORT)
                if listening:
                    status, body = http(PORT, "/")
                    page = body.decode("utf-8", "replace")
                    check(
                        "the phone page is served",
                        status == 200 and "Pair this device" in page and "/app.js" in page,
                        status,
                    )
                    status, _ = http(PORT, "/api/sidebar")
                    check("an unpaired request is refused", status == 401, status)
                    status, body = http(
                        PORT, "/pair", "POST", {"code": "ZZZZZZ", "name": "acceptance"}
                    )
                    payload = json.loads(body or b"{}")
                    check(
                        "an unknown pairing code is rejected without a token",
                        status == 403 and "token" not in payload,
                        status,
                    )
                    if args.reload:
                        # The replacement generation must serve the port too:
                        # the old library is never unloaded, so only an explicit
                        # release frees it.
                        before = activations(diagnostics_log)
                        result = subprocess.run(
                            [str(binary), "--reload-ui"],
                            env=env,
                            cwd=root,
                            capture_output=True,
                            timeout=60,
                        )
                        check(
                            "the reload request was accepted",
                            result.returncode == 0,
                            result.stderr.decode("utf-8", "replace")[-160:],
                        )
                        deadline = time.monotonic() + args.reload_timeout
                        reloaded = False
                        while time.monotonic() < deadline:
                            if activations(diagnostics_log) > before:
                                reloaded = True
                                break
                            time.sleep(0.5)
                        check("the UI hot reloaded", reloaded)
                        if reloaded:
                            check(
                                "the reloaded gateway listens again",
                                wait_for_health(PORT, time.monotonic() + 30.0),
                                PORT,
                            )
                            status, _ = http(PORT, "/api/sidebar")
                            check(
                                "the reloaded gateway still refuses unpaired requests",
                                status == 401,
                                status,
                            )
                            # If the replaced generation had kept the port, the
                            # new one would have reported a bind failure.
                            text = diagnostics_log.read_text("utf-8", "replace")
                            check(
                                "the reloaded generation owns the port",
                                "Could not listen on port" not in text,
                            )
            finally:
                app.terminate()
                try:
                    app.wait(timeout=20)
                except subprocess.TimeoutExpired:
                    app.kill()
                    app.wait(timeout=20)
        # The diagnostics log is the only place a failed reload explains itself,
        # and the isolated profile is removed with this block.
        if diagnostics_log.exists():
            (out_dir / "copie-app.log").write_bytes(diagnostics_log.read_bytes())

    time.sleep(0.5)
    check("closing the app releases the port", not port_open(PORT), PORT)

    (out_dir / "report.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    passed = not report["failed"]
    print(f"{len(report['checks'])} checks; failed: {report['failed'] or 'none'}")
    return 0 if passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
