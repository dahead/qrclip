<p align="center"><img src="web/logo.svg" alt="qrclip" width="310"></p>

# qrclip

Move text and files between your PC and your phone, tablet or another
computer, in both directions. Scan a QR code and the two are paired. No app,
no account: one small program on one computer, every device just uses its
browser.

Three words are used below. The **server** is the qrclip program. The
**host** is the device whose browser shows the QR code, usually the PC the
server runs on. A **device** is whatever joins the host: a phone that scans
the code, or anything else with a browser that opens the code's link.

![Host and phone, paired](docs/screenshot.png)

[The same in the light color scheme](docs/screenshot-light.png)

## Get it

1. Download the archive for Windows or Linux from the
   [releases page](https://github.com/dahead/qrclip/releases) (or from
   [Codeberg](https://codeberg.org/dahead/qrclip/releases)) and unpack it.
2. Start `qrclip.exe` (Windows) or `./qrclip` (Linux).
3. Open `http://localhost:8080`. On Windows this happens by itself.

## How to use

1. Scan the QR code on the host page with a phone's camera and open the link.
   A device without a camera opens the link under **Show link** instead.
2. Type a text or pick files on either device and press **Send**.
3. Copy the text or save the files on the other device.

Details:

- Texts and files can be up to 20 MB.
- With mouse and keyboard, files also go in by drag & drop or Ctrl+V, on the
  host and on a device alike.
- The link contains the key: type it on the other device, or pass it on only
  by a way you trust. Whoever has it can join while a seat is free.
- The pairing lasts until the host's tab is closed. A device does not have
  to scan again.
- A message to a locked phone arrives once the phone is back.
- The host copies received text to the clipboard while its tab is in front.
- **+ Add device** lets up to 7 devices join. Devices only talk to the host.
- **Join requests** (off by default): a device that scans a full
  pairing waits until you click **Allow** or **Deny** on the host.
- **Remove** and **New pairing** make devices forget the pairing.
- **Renew key** replaces the key. Connected devices stay paired, the old QR
  code stops working.
- A phone that has the page open already pairs with **Take photo of code**,
  without the camera app.
- The page is in English or German, depending on the browser.
- Host and device in different networks (phone on mobile data, PC in the
  office)? That works with a server on the internet instead of on the PC.

## Security

- End-to-end encrypted in the browser (NaCl secretbox).
- The key is only in the QR code. The server relays ciphertext and stores
  nothing.
- Only the host is the host: it claims its pairing with a secret of its own,
  so a device that joined cannot take its place, read what the other devices
  send or end the pairing. The address of a pairing without its key (as a
  proxy's log would show it) lets nobody in.
- The server also delivers the page, and with it the code that handles the
  key. Run it yourself or use one whose operator you trust. Over plain HTTP,
  anyone in the same network could tamper with the page as well; HTTPS
  prevents that.

## Server

```
qrclip [--listen ADDR:PORT] [--public-url URL] [--trust-proxy]
       [--data-budget MIB] [--queue-memory MIB] [--max-rooms N]
       [--max-rooms-per-address N] [--stats MINUTES]
       [--no-mdns] [--browser | --no-browser]
```

| Option | Environment | Default | Purpose |
|---|---|---|---|
| `--listen` | `QRCLIP_LISTEN` | `0.0.0.0:8080` | Address to listen on |
| `--public-url` | `QRCLIP_PUBLIC_URL` | – | Address put into the QR code |
| `--trust-proxy` | `QRCLIP_TRUST_PROXY=1` | off | Take the client address from `X-Forwarded-For` |
| `--data-budget` | `QRCLIP_DATA_BUDGET` | unlimited | MiB each client address may send at once and again per hour |
| `--queue-memory` | `QRCLIP_QUEUE_MEMORY` | 256 | MiB for frames waiting for slow devices, all pairings together |
| `--max-rooms` | `QRCLIP_MAX_ROOMS` | 10000 | Pairings the server holds at once |
| `--max-rooms-per-address` | `QRCLIP_MAX_ROOMS_PER_ADDRESS` | a fiftieth of `--max-rooms` | Pairings each client address may hold open at once, at least 2 |
| `--stats` | `QRCLIP_STATS` | never | Print load figures every so many minutes |
| `--no-mdns` | – | off | Do not announce the server as `qrclip.local` |
| `--browser`, `--no-browser` | – | on for Windows, off elsewhere | Open the host page at startup |
| `--version` | – | – | Show the version |

The QR code needs an address the other device can reach. The host page
offers the server's LAN addresses and the name `qrclip.local`; pick the
network that device is on.

**Linux service (systemd):**

```sh
install -m 755 qrclip /usr/local/bin/qrclip
install -m 644 deploy/qrclip.service /etc/systemd/system/qrclip.service
systemctl daemon-reload && systemctl enable --now qrclip
```

**Proxmox container:** run as root on the Proxmox host. It creates a small
Debian container with qrclip as a service and prints the address to open in
the browser, so no PC has to run the server.

```sh
curl -fsSLO https://raw.githubusercontent.com/dahead/qrclip/main/deploy/proxmox.sh
bash proxmox.sh              # new container
CTID=120 bash proxmox.sh     # update qrclip in container 120
```

Settings: `CTID`, `VERSION`, `CT_HOSTNAME`, `STORAGE` (default `local-lvm`),
`TEMPLATE_STORAGE` (`local`), `BRIDGE` (`vmbr0`), `FORGE` (`github`, or
`codeberg` to download from there).

## Server on the internet

A server with a public address pairs devices that are in different
networks, and nobody has to start a program first: open the address on one
device, scan with the other, done. qrclip does not do HTTPS itself, so it runs behind a reverse
proxy that does.

```sh
qrclip --listen 127.0.0.1:8080 --public-url https://qr.example.org --trust-proxy \
       --data-budget 500 --queue-memory 128 --max-rooms 500 --stats 10
```

Caddy:

```
qr.example.org {
    reverse_proxy 127.0.0.1:8080
}
```

nginx (inside the `server` block for the name, with its certificate):

```
location / {
    proxy_pass http://127.0.0.1:8080;
    proxy_http_version 1.1;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection "upgrade";
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
}
```

What the options do:

- `--public-url` is the address in the QR code. The server then accepts
  connections only from pages of that address, so no other website can use
  it as its relay. Open the host page under that address too; a page opened as
  `http://localhost:8080` no longer connects.
- `--trust-proxy` takes each client's address from the last entry of
  `X-Forwarded-For`, which Caddy sets by itself. Without it all clients look
  like the proxy and share one limit; the server warns about that at startup.
  Use it only if every request passes the proxy (listen on `127.0.0.1`),
  because a client that reaches the server directly could send that header
  itself.
- `--data-budget 500` lets each client address send 500 MiB at once and
  500 MiB more over every hour. Beyond that the server drops that address's
  frames until the budget has refilled. It tells the sending page for how
  long, so the page waits, continues at the pace of the refill instead of
  uploading what would be dropped, and shows on the entry that the server
  limits the data volume and about how long the transfer still takes. A
  transfer thus continues slowly instead of failing. A frame counts as soon
  as it arrives, even if it reaches nobody or is broken off, and once more for every further
  device it goes to. A client that ignores the wait and keeps uploading is
  disconnected once its address has sent 64 MiB that way. Without the option
  nothing is limited, which is right in the LAN.
- `--queue-memory 128` bounds the memory: frames wait in the server while
  the device they are for is too slow to take them, up to 16 per device.
  All of them together never take more than this many MiB (at least 16,
  256 if not set), and the devices of one client address no more than an
  eighth of it (at least 16), so devices that never read cannot use it up
  for everyone. At the ceiling further frames are dropped and the pages
  send them again, so set it to what the machine can spare.
- `--max-rooms 500` bounds the number of pairings; further ones are refused
  while the server is full. So that one client cannot fill it, each client
  address may hold only a fiftieth of them open, here 10 (at least 2), and
  `--max-rooms-per-address` sets another number. A pairing counts for the
  address that opened it, usually the host's, until everyone has left it;
  joining one is free. Raise the number if many hosts share one address, such
  as an office. A page that is refused keeps trying and gets in as soon as a
  place is free.
- `--stats 10` prints a line every 10 minutes: rooms and connections right
  now and the memory taken by waiting frames, and for the interval the
  admitted and refused connections, the relayed volume, the frames
  dropped over the data budget or for lack of memory and the connections
  ended for ignoring the budget or for a message without end. It contains no addresses, IDs or contents. With systemd it lands in the journal
  (`journalctl -u qrclip`).

Always on, with or without these options: each client address may hold 64
connections and open one new connection per second (60 at once after a
pause). It may have 128 sockets open in all, those that load the pages
included; behind a proxy (`--trust-proxy`) that count is the proxy's
business. A socket is closed when no complete request arrives on it for
10 seconds. An IPv6 /64 counts as one address, and so do all people behind one
shared address, such as an office or a mobile carrier. The /56 around an
IPv6 /64, which often belongs to one customer, may hold four times the
sockets, connections and pairings of one address, because it contains 256
of them.

Every socket takes a file descriptor. Linux often allows a program only 1024
of them; `deploy/qrclip.service` raises that to 65536 (`LimitNOFILE`), a
server started in another way may need `ulimit -n`.

The server keeps nothing on disk and no pairing survives a restart; the
pages reconnect by themselves and the host sets its pairing up again.

## Build

```sh
make build     # release build for this machine: target/release/qrclip
make dist      # dist/: static Linux tar.gz and Windows zip (needs mingw-w64)
make publish   # dist, tag v<version>, push, GitHub release (needs GITHUB_TOKEN;
               # with CODEBERG_TOKEN set, a Codeberg release as well)
```

## Troubleshooting

- A device cannot open the link: it must be in the same network as the host.
  Guest Wi-Fi often isolates devices from each other.
- A device shows as not connected: open the link again or scan once more.
- `qrclip.local` does not work on a phone: choose an IP address instead.
- With `--public-url` the host page never connects: open it under that address,
  not as `localhost` or by IP address.
- An entry says "the server limits the data volume": the data budget of your
  address on that server is used up. The transfer continues by itself as the
  budget refills, and the entry shows about how long it still takes.
- The page keeps reconnecting behind a proxy: start qrclip with
  `--trust-proxy`, otherwise all users share the proxy's connection limit.
