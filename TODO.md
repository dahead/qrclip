# TODO

Ideas for later extensions, roughly sorted by benefit. The numbers are stable IDs:
they are never reassigned, so gaps appear when items are done or dropped.

- [ ] **1. Knock to join:** When a phone scans a full pairing, it shows
      "Waiting for approval on the PC …", and the PC shows "Another device wants
      to join · Allow". One click grows the group and lets it in, without anyone
      having to pick "+ Add device" first. Deliberately without offline
      delivery: messages only go to devices of the running session.
      A switch on the PC page turns it on or off (remembered in `localStorage`,
      off by default = a full pairing simply refuses further devices). Open
      question: a stricter mode in which even the first phone has to be
      approved, i.e. the room starts with room for the host only.

- [ ] **2. Catch up on auto-copy:** If a text arrives while the PC tab is in the
      background, put it on the clipboard at the next focus. Plus a counter in
      the tab title, e.g. "(1) QR-Clip".
- [ ] **3. Ctrl+V on the PC sends directly**, without clicking into the input
      field first (can be turned off).
- [ ] **4. Key rotation:** new pairing with a new key without the phone having to
      scan again (hand the new key over the existing channel).
- [ ] **5. HTTPS directly in the server** (rustls) or a guide for a reverse proxy.
      The goal is what browsers allow only on HTTPS pages:
      - live QR scanning on the phone page (`getUserMedia`): hold the camera at
        the code and it pairs, instead of taking a photo and confirming it;
      - a page that nobody in the same network can tamper with to steal the key
        (plain HTTP protects the messages, but not the delivered JavaScript);
      - `navigator.clipboard`, e.g. for a paste button;
      - an installable web app with "Share → QR-Clip" (Web Share Target) on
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
- [ ] **6. Connection limit per IP address** in the server.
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
- [ ] **20. Keep the Send button while the other side is away:** today the
      whole composer disappears when no device is connected, although messages
      can already wait in the queue. Keep it and let the button itself say
      "Send once connected" in the waiting color.
- [ ] **21. Copy button shows what is on the clipboard:** the card whose text
      was copied last keeps showing "Copied ✓" instead of for 1.5 s only. Fits
      together with catching up on auto-copy (item 2).
