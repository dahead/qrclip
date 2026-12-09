<p align="center"><img src="docs/logo.svg" alt="qrclip" width="310"></p>

# qrclip

Text vom Smartphone an den PC senden, ohne Abtippen: Die PC-Seite zeigt einen
QR-Code, das Smartphone scannt ihn mit der normalen Kamera-App und kann danach
Texte schicken (auch in die Gegenrichtung). Auf PC und Smartphone wird nichts
installiert, beide nutzen nur den Browser.

## Ablauf

1. Am PC `http://<server>:8080` öffnen → QR-Code erscheint.
2. QR-Code mit der Smartphone-Kamera scannen, Link öffnen.
3. Text einfügen, **Senden**.
4. Am PC erscheint der Text; ist der Tab im Vordergrund, landet er direkt in
   der Zwischenablage, sonst per **Kopieren**.

Die Kopplung bleibt bestehen, solange der PC-Tab offen ist. Das Smartphone
merkt sie sich, ein erneutes Scannen ist nicht nötig.

## Sicherheit

- Der QR-Code enthält Sitzungs-ID und 256-Bit-Schlüssel. Der Schlüssel steht
  im URL-Fragment (`#…`) und wird vom Browser nie an den Server geschickt.
- Texte werden im Browser mit NaCl secretbox (XSalsa20-Poly1305, tweetnacl)
  verschlüsselt. Der Server leitet nur Chiffretext weiter, speichert nichts
  und protokolliert keine Inhalte.
- Manipulierte oder fremde Nachrichten scheitern an der Authentifizierung und
  werden verworfen; wiederholt eingespielte Nachrichten werden erkannt.
- Strikte Content-Security-Policy: nur eigene, eingebettete Skripte.
- Grenze: Über reines `http://` könnte jemand im selben Netz die ausgelieferte
  Seite manipulieren. Für den Einsatz außerhalb eines vertrauenswürdigen
  Netzes einen HTTPS-Reverse-Proxy vorschalten.

## Bauen

```sh
cargo build --release --target x86_64-unknown-linux-musl   # statisch, läuft auf jedem Linux
cargo build --release --target x86_64-pc-windows-gnu       # qrclip.exe (benötigt mingw-w64)
```

Die Weboberfläche ist in die Programmdatei eingebettet; es gibt nur diese eine Datei.

## Aufruf

```
qrclip [--listen ADRESSE:PORT] [--public-url URL]
```

| Option | Umgebungsvariable | Standard | Zweck |
|---|---|---|---|
| `--listen` | `QRCLIP_LISTEN` | `0.0.0.0:8080` | Lauschadresse |
| `--public-url` | `QRCLIP_PUBLIC_URL` | – | Adresse im QR-Code, z. B. hinter Reverse-Proxy |

Ohne `--public-url` nimmt der QR-Code die Adresse, unter der die PC-Seite
geöffnet wurde. Wird sie am Server selbst über `localhost` geöffnet, bietet
die Seite die LAN-Adressen des Servers zur Auswahl an.

## Betrieb

### Linux / Proxmox-LXC

```sh
install -m 755 qrclip /usr/local/bin/qrclip
install -m 644 deploy/qrclip.service /etc/systemd/system/qrclip.service
systemctl daemon-reload
systemctl enable --now qrclip
```

### Windows

`qrclip.exe` starten (Doppelklick oder Konsole). Beim ersten Start fragt die
Windows-Firewall nach der Freigabe; alternativ als Administrator:

```powershell
New-NetFirewallRule -DisplayName "qrclip" -Direction Inbound -Protocol TCP -LocalPort 8080 -Action Allow
```

Für Dauerbetrieb eine Aufgabe in der Aufgabenplanung mit Trigger „Beim
Systemstart“ anlegen.

### HTTPS mit Caddy

```
qr.example.org {
    reverse_proxy 127.0.0.1:8080
}
```

qrclip dann mit `--listen 127.0.0.1:8080 --public-url https://qr.example.org`
starten. Über HTTPS funktionieren zusätzlich der **Einfügen**-Button am
Smartphone und das automatische Kopieren am PC zuverlässiger.

## Hinweise

- Smartphone und Server müssen sich erreichen können. Gäste-WLANs isolieren
  Geräte oft voneinander (Client Isolation).
- Maximale Textlänge: 20 MB. Lange Texte werden komprimiert und in Teilen
  übertragen, der Sender sieht den Fortschritt.
- Ist die Gegenstelle gerade nicht verbunden (z. B. Smartphone gesperrt),
  wartet der Text und wird zugestellt, sobald sie wieder da ist – solange die
  Seite des Senders geöffnet bleibt.
