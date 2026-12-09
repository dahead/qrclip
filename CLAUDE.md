# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project

QR-Clip (`qrclip`): sends text and files from a smartphone to a PC (and back) without retyping. The PC page shows a QR code, the phone scans it with its stock camera app, and texts and files then travel end-to-end encrypted through a small WebSocket relay. Nothing is installed on PC or phone; the server is a single Rust binary with the web UI embedded.

## Commands

```sh
cargo run --release                        # serves on 0.0.0.0:8080; open http://localhost:8080 on the PC
cargo run -- --listen 127.0.0.1:18080      # alternate port (also: QRCLIP_LISTEN, QRCLIP_PUBLIC_URL)
cargo fmt && cargo clippy --all-targets    # must be warning-free
cargo test                                 # all tests
cargo test relay::tests::rejects_full_room # single test
cargo build --release --target x86_64-unknown-linux-musl  # static Linux binary (Proxmox LXC)
cargo build --release --target x86_64-pc-windows-gnu      # qrclip.exe (needs mingw-w64)
make dist                                  # check + release archives for DIST_TARGETS into dist/
make publish                               # dist + tag v<Cargo.toml version> + Codeberg release (CODEBERG_TOKEN)
```

Releases: bump `version` in `Cargo.toml` and commit first; the release script refuses a dirty tree or an existing tag on another commit. More platforms go into `DIST_TARGETS` in the Makefile (macOS/ARM via `cargo-zigbuild`, listed in `ZIGBUILD_TARGETS`).

There is no JS build step, bundler or JS test suite. Web files are embedded at compile time, so **any change under `web/` requires rebuilding and restarting the server** to take effect.

## Architecture

**Trust model (the core design constraint).** The QR code encodes `<base>/s#<sid>.<key>`: a 16-byte session ID and a 32-byte key, both base64url. The key lives only in the URL fragment, which browsers never send to the server. The server sees the session ID and ciphertext only. Do not add anything that moves the key or plaintext to the server (logging, query parameters, server-side QR generation).

**Two protocol layers:**
- Connection: `/ws/<sid>?d=<device id>`, the PC adds `&h=1&c=<capacity>`. A room is a star: the PC is the host, phones (guests) see and reach only the host, never each other; the server enforces this. Capacity counts the host, defaults to 2 (strict 1:1) and goes up to 8; only the host can raise it (`+ Add device` on the PC sends the control frame `{"type":"capacity","n":3}`), and the PC keeps it in `sessionStorage`. A seat stays free for the host while it is away, so a reloading PC always gets back in; a second host is refused. The device ID (16 random bytes, base64url; `sessionStorage` on the PC, `localStorage` on the phone) lets a device that reconnects replace its own stale connection instead of being locked out until the idle timeout. The server ends connections with close codes: 4001 replaced by the same device (the client then does *not* reconnect on its own, otherwise two tabs of one device would evict each other forever; it reconnects when the tab becomes visible again), 4002 room full (the phone keeps retrying, so it gets in once the PC raises the capacity), 4003 server busy, 4004 removed by the host, 4005 pairing ended by the host (after the last two the phone deletes its key and does not reconnect).
- Removing and ending: the host's control frame `{"type":"remove","device":"<id>"}` closes that phone with 4004 and refuses its device ID for as long as the room exists (also when it is away right now); the PC keeps the removed IDs in `sessionStorage` and removes such a device again if it reappears, because the server forgets them once the room was empty. The PC also lowers the capacity by one (never below 2), so the freed seat is not open to anyone with a photographed code. `{"type":"end"}` closes everyone with 4005, the host included, and drops the room; "New pairing" sends it before it creates the new key. Phones that are away at that moment keep their key until it expires: the phone stores the time the PC was last reachable and deletes the pairing after 24 h without contact.
- Client → server: `<base64>` (to every device the sender may reach), `<device id>:<base64>` (to one device; the clients always address their frames) or one of the host's JSON control frames.
- Server → client: JSON `{"type":"peers","count":n,"devices":[ids]}` (devices this client can reach: for the host all phones, for a phone just the host) and `{"type":"msg","from":"<device id>","data":"<base64>"}` (forwarded ciphertext; `from` is set by the server, so replies and acks go back to the right device).
- Client → client (inside the ciphertext): plaintext is `u16 header length || header JSON || body bytes`, sealed with NaCl secretbox as `base64(nonce || box)`. A text is UTF-8, deflate-compressed when that helps (`CompressionStream`, works without HTTPS), and split into parts of 600 KiB: header `{t:"part", id, i, n, z}` plus the part as body. A file uses the same path; part 0 additionally carries `f: {name, type}` (sanitized on receipt). Part 0 of every message also carries `g: {id, i, n}`: everything sent with one press of Send (a text and any number of files) forms a group of `n` messages, and the receiver shows the group as one history entry, sorted by `i`; a message without a valid `g` stands alone. Already-compressed formats (JPEG, PNG, ZIP, video ...) are not deflated. A received file becomes a Blob that keeps its MIME type only for raster images (preview via `blob:` URL, allowed in the CSP's `img-src`); everything else is `application/octet-stream`, so e.g. `text/html` from the peer never renders. The receiver acks every part (`{t:"ack", id, i}`), even duplicates, and answers `{t:"done", id}` once the text is complete (again for every later duplicate); parts of completed IDs are dropped (replay protection). Part acks only drive the send window (at most 4 parts unacked, so the server's per-peer queue never overflows); a text counts as delivered only on `done`.
- Delivery guarantee: the sender queues texts even without a peer and keeps them until every target sent `done`. Targets are all devices seen in this session (fixed when the text is first sent), so a phone that is briefly locked still gets it when it returns with the same device ID; there is deliberately no delivery to devices that were never there, and nothing survives closing the sender's page. The send window and acks are tracked per target device; the UI shows "delivered to x of y" for groups. A removed device stops being a target, and deleting a history entry that is not delivered yet takes its messages out of the queue. It resends unacked parts whenever the device list changes, and after 20 s without progress; if all parts were acked but `done` is missing (receiver reloaded), it resends the whole text. The server closes connections silent for 75 s (no pong), so locked phones drop out of the peer count instead of swallowing messages.
- The server forwards a client frame only if its data is non-empty standard base64 (and the optional target a valid device ID). The size limits must stay aligned: 1 MiB in the server's WebSocket handler, 1000 K chars as the client-side frame limit in `channel.js`, 600 KiB per part. Texts and files are capped at 20 MB (uncompressed).

**Server (`src/`):** `relay` holds the room map (session ID → peers with bounded mpsc senders) behind a std `Mutex` that is never held across `.await`. It caps rooms and peers per room (capacity, see above) and drops messages when a peer's queue is full. `ws` validates session ID, device ID and payload, then runs a reader loop (with an idle timeout) plus a writer task that also sends pings. `assets` serves the embedded files from a static table and adds the security headers. `info` (`/api/info`) gives the PC page the address to put in the QR code: `--public-url` if set, otherwise LAN IPv4 addresses with their interface names, ranked so that the phone's likely network comes first (link-local dropped; VPN/virtual adapters by name and CGNAT last; then 192.168 before 172.16/12 and 10/8). The PC page remembers the user's pick in `localStorage`. `/api/info` also reports the server `version`, shown small at the bottom of the PC page. `instance`: if the port is taken at startup, the server asks `/api/info` on it; the same qrclip version just gets its page opened (a second double-click on Windows means "open qrclip"), an older qrclip or a foreign program is an error with a hint. Keep `public_url` in `/api/info`: it is how other versions recognize a qrclip. That matters because a page opened via `localhost` would otherwise encode an address the phone cannot reach.

**Web (`web/`):** ES modules on top of two vendored classic scripts that expose globals (`window.nacl` from tweetnacl, `qrcode` from qrcode-generator).
- `crypto.js` handles the pairing format and seal/open.
- `codec.js` turns text and files into bytes (compression, size limits, splitting, file name/type sanitizing); `transfer.js` holds the `Outbox` (send window) and `Inbox` (reassembly, duplicate detection).
- `channel.js` is an `EventTarget` wrapping the WebSocket. It emits `state`, `peers`, `text`, `file`, `progress`, `delivery`, `ack` and `error`, and reconnects with backoff and on `visibilitychange` (forcing a fresh socket after 30 s hidden), because phones drop sockets when locked.
- `i18n.js` translates the UI: English is the default and fallback, German (and later more) is picked from `navigator.languages`. Strings live in `i18n/<lang>.json`; static HTML text carries `data-i18n`, `data-i18n-placeholder` or `data-i18n-aria-label` (the HTML already holds the English text), JS uses `t(key, params)` with `{name}` placeholders. Until the strings are loaded, `data-i18n-pending` on `<html>` hides `main`, so English does not flash up. Pages await `initI18n()` before anything else.
- `zip.js` is a minimal ZIP writer without compression; "Save all" on a card bundles its received files into one archive, because Safari cancels a download when the page starts the next one.
- `history.js` renders the history: one `Card` per group with its text, files, previews, save links and a delete button (deleting frees the card's blob URLs), and the full-screen image viewer (a `<dialog>` that pages through all history images with arrows, arrow keys and swipes).
- `ui.js` holds the shared pieces used by both pages: the conversation (composer, delivery status per group, deleting entries and "Clear history"), the attachment tray (picked, dropped or pasted files wait in the composer and go out only with Send; drag & drop and Ctrl+V are PC only), the status line, clipboard handling, and the `.when-paired` / `.when-unpaired` visibility toggling driven by the peer count.
- `pc.js` and `phone.js` are the page entry points. The PC page lists its phones (connected or away) with a Remove button. The PC stores the pairing in `sessionStorage` (gone when the tab closes); the phone stores it in `localStorage` and strips the fragment from the URL after reading it.

## Constraints that are easy to break

- **No WebCrypto.** `crypto.subtle` is missing on plain `http://` LAN origins, and the server must work over HTTP in the LAN. That is why tweetnacl is used; `crypto.getRandomValues` does work without HTTPS. Similarly, `navigator.clipboard` exists only in secure contexts, so `copyText` falls back to `execCommand('copy')`.
- **Strict CSP** (`script-src 'self'; style-src 'self'`): no inline scripts, inline styles or `style=` attributes, and no CDNs. Vendor libraries are copied into `web/vendor/`.
- **New web files** must be registered in the `ASSETS` table in `src/assets.rs` (served under `/assets/<name>`). The HTML pages are served only via `/` (PC) and `/s` (phone).
- **Received text** is rendered with `textContent` only, never as HTML.
- **Hiding elements:** use the `hidden` attribute. CSS forces `[hidden] { display: none !important; }`.

## Conventions

- **Language:** UI text goes through i18n, never hard-coded: add the key to every `web/i18n/*.json` (tests check that all languages have the same keys and that every key used in HTML/JS exists). A new language needs its JSON file, an entry in the `ASSETS` table and in `LANGUAGES` in `i18n.js`. Everything else is English without exception: code, comments, identifiers, all strings outside the language packs (CLI output, error messages, tests), commit messages, tags, release notes, README, TODO and all other docs and scripts. The only non-English content is the translated language packs (`web/i18n/de.json` etc.).
- **Rust:** no `unsafe`, no `unwrap()`/`expect()` outside tests; clippy and fmt must be clean.
- **File size:** at most 600 lines per file.
- **Comments:** only what the code cannot say itself (the *why*, constraints, non-obvious consequences); never restate the code, never reference other files by name.
- **Git:** commit as `dahead <dahead@mailbox.org>` via `git -c user.name=... -c user.email=...`. The remote is `codeberg.org/dahead/QR-Clip` (private).
