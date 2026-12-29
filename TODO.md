# TODO

Ideas for later extensions, roughly sorted by benefit. The numbers are stable IDs:
they are never reassigned, so gaps appear when items are done or dropped.

- [ ] **1. Knock to join, stricter mode:** phones that scan a full pairing
      can already ask to be let in (switch on the PC page). Open: a mode in
      which even the first phone has to be approved, i.e. the room starts
      with room for the host only.

- [ ] **2. Catch up on auto-copy:** If a text arrives while the PC tab is in the
      background, put it on the clipboard at the next focus. Plus a counter in
      the tab title, e.g. "(1) qrclip".
- [ ] **3. Ctrl+V on the PC sends directly**, without clicking into the input
      field first (can be turned off).
- [ ] **5. HTTPS directly in the server** (rustls) or a guide for a reverse proxy.
      The goal is what browsers allow only on HTTPS pages:
      - live QR scanning on the phone page (`getUserMedia`): hold the camera at
        the code and it pairs, instead of taking a photo and confirming it;
      - a page that nobody in the same network can tamper with to steal the key
        (plain HTTP protects the messages, but not the delivered JavaScript);
      - `navigator.clipboard`, e.g. for a paste button;
      - an installable web app with "Share → qrclip" (Web Share Target) on
        the phone.

      Open question: no public CA issues certificates for LAN addresses, and a
      self-signed one shows a warning page on the phone, so plain HTTP stays the
      default in the LAN and these features appear only where the page runs on
      HTTPS.

      An HTTPS setup should not use 256-bit elliptic curves for the certificate
      or the key exchange: since December 2026 they are suspected to be
      weakened (NSA lists only curves of 384 bits or more, Chrome stops trusting
      certificates on the most common 256-bit curve on 2027-03-15). The message
      encryption is not affected, it is symmetric with the key from the QR code.
- [ ] **11. Confirm the pairing with a short code:** both sides show 4 characters
      or emojis derived from the key and the device IDs, so it is visible
      *which* device is in the room, not just how many.
- [ ] **13. Stream large files:** the 20 MB cap exists because everything is
      assembled in memory. Read with `Blob.slice` when sending and build the
      Blob piece by piece when receiving; parts and send window already exist.
- [ ] **14. Progress with speed and remaining time** for large files, plus cancel
      on the receiving side.
- [ ] **15. Direct connection via WebRTC** in the LAN with the relay as fallback.
      Large rework, only worth it together with streaming large files.
- [ ] **17. Recognize links and codes:** URLs in received text become clickable
      links (built as `<a>` elements, text still set via `textContent`), and a
      separate copy button for detected one-time codes.
- [ ] **18. Data budget on a public server:** a volume limit per room and per
      client network (some hundred MB per hour), so nobody uses the relay as a
      free data line. Open: how the sender learns that it was held back.
- [ ] **19. Room limit that fits the memory:** up to 16 MiB can wait per slow
      receiver, so the 10,000 rooms the server allows are more than a small
      machine holds. Make the limit an option or derive it from the memory.
- [ ] **20. Counters for the operator:** rooms, connections, refused attempts
      and relayed volume as a periodic log line, never contents or addresses.
