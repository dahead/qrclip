<p align="center"><img src="web/logo.svg" alt="qrclip" width="310"></p>

# qrclip

Move text and files between your phone and your PC, in both directions.
Scan a QR code and the two are paired. No app, no account: one small program
on the PC, the phone just uses its browser.

![PC and phone, paired](docs/screenshot.png)

[The same in the light color scheme](docs/screenshot-light.png)

## Get it

1. Download the archive for Windows or Linux from the
   [releases page](https://codeberg.org/dahead/qrclip/releases) and unpack it.
2. Start `qrclip.exe` (Windows) or `./qrclip` (Linux).
3. Open `http://localhost:8080`. On Windows this happens by itself.

## How to use

1. Scan the QR code on the PC page with the phone's camera and open the link.
2. Type a text or pick files on either device and press **Send**.
3. Copy the text or save the files on the other device.

Details:

- Texts and files can be up to 20 MB.
- The pairing lasts until the PC tab is closed. The phone does not have to
  scan again.
- A message to a locked phone arrives once the phone is back.
- The PC copies received text to the clipboard while its tab is in front.
- **+ Add device** lets up to 7 phones join. Phones only talk to the PC.
- **Join requests** (off by default): a phone that scans a full
  pairing waits until you click **Allow** or **Deny** on the PC.
- **Remove** and **New pairing** make phones forget the pairing.
- **Renew key** replaces the key. Connected phones stay paired, the old QR
  code stops working.
- Phone page already open? **Take photo of code** pairs without the camera app.
- The page is in English or German, depending on the browser.

## Security

- End-to-end encrypted in the browser (NaCl secretbox).
- The key is only in the QR code. The server relays ciphertext and stores
  nothing.

## Server

```
qrclip [--listen ADDR:PORT] [--public-url URL] [--trust-proxy]
       [--data-budget MIB] [--max-rooms N] [--stats MINUTES]
       [--no-mdns] [--browser | --no-browser]
```

| Option | Environment | Default | Purpose |
|---|---|---|---|
| `--listen` | `QRCLIP_LISTEN` | `0.0.0.0:8080` | Address to listen on |
| `--public-url` | `QRCLIP_PUBLIC_URL` | – | Address put into the QR code |
| `--trust-proxy` | `QRCLIP_TRUST_PROXY=1` | off | Take the client address from `X-Forwarded-For` |
| `--data-budget` | `QRCLIP_DATA_BUDGET` | unlimited | MiB each client address may send at once and again per hour |
| `--max-rooms` | `QRCLIP_MAX_ROOMS` | 10000 | Pairings the server holds at once |
| `--stats` | `QRCLIP_STATS` | never | Print load figures every so many minutes |
| `--no-mdns` | – | off | Do not announce the server as `qrclip.local` |
| `--browser`, `--no-browser` | – | on for Windows, off elsewhere | Open the PC page at startup |
| `--version` | – | – | Show the version |

The QR code needs an address the phone can reach. The PC page offers the
server's LAN addresses and the name `qrclip.local`; pick the network your
phone is on.

**Linux service (systemd):**

```sh
install -m 755 qrclip /usr/local/bin/qrclip
install -m 644 deploy/qrclip.service /etc/systemd/system/qrclip.service
systemctl daemon-reload && systemctl enable --now qrclip
```

**Proxmox container:** run as root on the Proxmox host. It creates a small
Debian container with qrclip as a service and prints the address to open on
the PC, so no PC has to run the server.

```sh
curl -fsSLO https://codeberg.org/dahead/qrclip/raw/branch/main/deploy/proxmox.sh
bash proxmox.sh              # new container
CTID=120 bash proxmox.sh     # update qrclip in container 120
```

Settings: `CTID`, `VERSION`, `CT_HOSTNAME`, `STORAGE` (default `local-lvm`),
`TEMPLATE_STORAGE` (`local`), `BRIDGE` (`vmbr0`).

**Behind Caddy with HTTPS:**

```
qr.example.org {
    reverse_proxy 127.0.0.1:8080
}
```

```sh
qrclip --listen 127.0.0.1:8080 --public-url https://qr.example.org --trust-proxy
```

With `--public-url` the server accepts connections only from pages of that
address, so no other website can use it as its relay.

Each client address may hold 64 connections and open one new connection per
second (60 at once after a pause); an IPv6 /64 counts as one address. Behind
a proxy all clients would share the proxy's address and with it one limit.
`--trust-proxy` takes the address from the last entry of `X-Forwarded-For`
instead, which Caddy sets by itself. Use it only if every request passes the
proxy (listen on `127.0.0.1`), because a client that reaches the server
directly could send that header itself.

**On the internet**, also bound what one client address can cost you:

```sh
qrclip --listen 127.0.0.1:8080 --public-url https://qr.example.org --trust-proxy \
       --data-budget 500 --max-rooms 500 --stats 10
```

- `--data-budget 500` lets each client address send 500 MiB at once and
  500 MiB more over every hour. Beyond that the server drops that address's
  frames until the budget has refilled; the pages send them again, so a
  transfer continues slowly instead of failing. A frame sent to several
  phones counts once per phone.
- `--max-rooms` bounds the memory: for every connected device up to 16 MiB
  can wait in the server while that device is too slow to take it. Normal
  use needs a small fraction of that.
- `--stats 10` prints a line every 10 minutes: rooms and connections right
  now, and for the interval the admitted and refused connections, the
  relayed volume and the frames dropped over the data budget. It contains no
  addresses, IDs or contents.

## Build

```sh
make build     # release build for this machine: target/release/qrclip
make dist      # dist/: static Linux tar.gz and Windows zip (needs mingw-w64)
make publish   # dist, tag v<version>, push, Codeberg release (needs CODEBERG_TOKEN)
```

## Troubleshooting

- The phone cannot open the link: both devices must be in the same network.
  Guest Wi-Fi often isolates devices from each other.
- The phone shows as not connected: open the link again or scan once more.
- `qrclip.local` does not work on the phone: choose an IP address instead.
