<p align="center"><img src="web/logo.svg" alt="qrclip" width="310"></p>

# qrclip

Move text and files between your phone and your PC without retyping, in
both directions. Open the page on your PC, scan the QR code with your phone's
camera, done. Nothing to install on either device: both just use the browser.

![PC and phone, paired, dark color scheme](docs/screenshot.png)

![PC and phone, paired, light color scheme](docs/screenshot-light.png)

## How to use

1. On the PC, open `http://<server>:8080`. A QR code appears.
2. Scan it with the phone's camera app and open the link.
3. Type or paste a text (or pick a file) on either device and press **Send**.
4. It shows up on the other device. Copy it with **Copy**, or save the file.
   The PC copies received text to the clipboard automatically while its tab
   is in the foreground.

The pairing lasts as long as the PC tab stays open. The phone remembers it,
so there is no need to scan again; it deletes the key on its own once the PC
has not been reachable for 24 hours. If the phone page is already open but not
paired (any more), its **Take photo of code** button takes a photo of the QR code and
pairs in the same tab, without a detour through the camera app. Texts and files can be up to 20 MB. If the
other device is offline for a moment (e.g. a locked phone), the message waits
and is delivered once it is back, as long as the sender's page stays open.

Every history entry can be deleted with its “×”, and “Clear history” empties
the whole list; deleting an entry that is still on its way also stops sending
it. The PC lists its phones and can remove one, which makes that phone forget
the pairing. “New pairing” does the same for all connected phones.

The page is in English, or in German if that is the browser's language.

## Security

- End-to-end encrypted in the browser (NaCl secretbox). The key is only in
  the QR code and never reaches the server; the server relays ciphertext,
  stores nothing and logs no content.
- Each pairing connects one PC with one phone. To let colleagues share too,
  choose “+ Add device” on the PC (up to 7 phones); phones only talk to the PC,
  never to each other.
- On plain `http://`, someone on the same network could tamper with the page
  itself. Outside a trusted network, put qrclip behind HTTPS (see below).

## Running the server

qrclip is a single binary with the web UI built in. Prebuilt archives for
Linux (static) and Windows are on the
[releases page](https://codeberg.org/dahead/QR-Clip/releases). To build yourself:

```sh
make build     # release build for this machine: target/release/qrclip
make dist      # dist/: static Linux tar.gz and Windows zip (needs mingw-w64)
make publish   # dist, tag v<version>, push, Codeberg release (needs CODEBERG_TOKEN)
```

```
qrclip [--listen ADDR:PORT] [--public-url URL] [--browser | --no-browser]
```

| Option | Environment | Default | Purpose |
|---|---|---|---|
| `--listen` | `QRCLIP_LISTEN` | `0.0.0.0:8080` | Address to listen on |
| `--public-url` | `QRCLIP_PUBLIC_URL` | – | Address put into the QR code, e.g. behind a reverse proxy |
| `--browser`, `--no-browser` | – | on for Windows, off elsewhere | Open the PC page in the browser at startup |

If the page is opened via `localhost` on the server itself, it lets you pick
one of the server's LAN addresses for the QR code. The likeliest one comes
first (VPN and virtual adapters last), and the page remembers your choice.

The server also announces itself in the LAN as `qrclip.local` (mDNS), offered
as the last entry of that choice. A QR code built on the name keeps working
when the PC gets another IP address, so the phone does not have to scan again.
Some phones (older Android) and Wi-Fi networks that block multicast cannot
resolve the name; pick an IP address then. If the name is already taken in the
LAN, a numbered one such as `qrclip-2.local` is used. Nothing is announced with
`--public-url` or when the server listens on localhost only.

**Linux (systemd):**

```sh
install -m 755 qrclip /usr/local/bin/qrclip
install -m 644 deploy/qrclip.service /etc/systemd/system/qrclip.service
systemctl daemon-reload && systemctl enable --now qrclip
```

**Windows:** double-click `qrclip.exe` and allow it through the firewall when
asked. The PC page opens in the browser; close the console window to stop.

**HTTPS with Caddy:**

```
qr.example.org {
    reverse_proxy 127.0.0.1:8080
}
```

Start qrclip with `--listen 127.0.0.1:8080 --public-url https://qr.example.org`.
Over HTTPS, the phone's **Paste** button and automatic copying on
the PC work more reliably.

## Troubleshooting

- The phone must be able to reach the server. Guest Wi-Fi networks often
  isolate devices from each other.
- The PC page says the phone is not connected: open the link on the phone
  again or scan the QR code once more.
