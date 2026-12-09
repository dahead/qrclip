# TODO

Ideas for later extensions, roughly sorted by benefit.

- [ ] **Knock to join:** When a phone scans a full pairing, it shows
      "Waiting for approval on the PC …", and the PC shows "Another device wants
      to join · Allow". One click grows the group and lets it in, without anyone
      having to pick "+ Add device" first. Deliberately without offline
      delivery: messages only go to devices of the running session.

- [ ] **Catch up on auto-copy:** If a text arrives while the PC tab is in the
      background, put it on the clipboard at the next focus. Plus a counter in
      the tab title, e.g. "(1) QR-Clip".
- [ ] **Ctrl+V on the PC sends directly**, without clicking into the input
      field first (can be turned off).
- [ ] **Key rotation:** new pairing with a new key without the phone having to
      scan again (hand the new key over the existing channel).
- [ ] **HTTPS directly in the server** (rustls) or a guide for a reverse proxy.
      That would enable `navigator.clipboard` and an installable web app with
      "Share → QR-Clip" (Web Share Target) on the phone.
- [ ] **Connection limit per IP address** in the server.
- [ ] **Cancel pending texts:** a button on the history entry to take a text
      that has not been delivered yet out of the queue.
