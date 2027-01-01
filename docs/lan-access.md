# LAN access

Settings → **LAN access** lets a phone or tablet on the same network use this
computer's copie sessions from a browser. The switch is off by default.

## How a phone connects

1. Turn on **Allow phones on this network**.
2. Scan the QR code with the phone camera, or open the address shown and type the
   six-digit pairing code.
3. The browser stores a device token and opens the session list.

A pairing code is single use and expires after five minutes. The token is kept
as a SHA-256 hash in `config.toml`; revoking a device there removes it from the
list and its token stops working immediately.

## What the phone shows

- Sessions grouped by project, like the desktop sidebar, including its hidden
  rows and pins.
- The live transcript: streamed text, thinking blocks, and tool rows.
- Every image already in the transcript, plus a file browser rooted at the
  session's working directory (text previews and image viewer).

The phone sends a message with **Send**; while a turn is running it queues the
text as a steer with **Stop** available. Prompts run on this computer, and the
desktop panel shows both sides of the conversation because both are attachments
on the same session.

## What the gateway refuses

The gateway is a byte proxy for the session API plus a small sandbox. It never
forwards requests that read the disk, change credentials, or reconfigure tools:
`read_file`, `find_files`, `search_text`, `file_status`, `set_api_key`,
`clear_api_key`, `runtime_command`, `applet_action`, `configure_tools`, and
`set_session_env` are rejected before they reach the runtime.

Files and images come from `/api/files`, `/api/file`, and `/api/image`, which
resolve paths inside the session's working directory only. Absolute paths,
`..`, and symlinks that escape the root are refused, `.git` is hidden, text is
capped at 256 KiB, and images must be a recognised type under 20 MB.

## Security notes

- Traffic is plain HTTP on the local network. A device token can be observed by
  another machine on the same network; use this only on a network you trust.
- Only loopback, private, and link-local addresses may connect. Requests from a
  public address receive 403.
- At most eight connections are served at once, and repeated failed pairing or
  token attempts from one address are throttled.
- Closing the switch stops the listener. Every desktop window shares one
  listener, so opening another window does not change the address. A UI hot
  reload releases the port before the replacement generation takes over and
  binds it again, and the phone page reconnects on its own.

## Configuration

```toml
[lan]
enabled = false
port = 26743
devices = []
```

The port is chosen to avoid common services; any port from 1024 to 65535 is
accepted, and a port that is already in use is reported instead of silently
replaced. On Windows the first listen may prompt for a firewall allowance.

## Limits

- iOS cannot install the page as a standalone app without HTTPS; use it in
  Safari.
- Video and PDF previews are not offered on the phone.
- The phone lists sessions; it does not mirror the desktop canvas layout.
