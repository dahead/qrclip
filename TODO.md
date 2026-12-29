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

## Security

Found in a review of the relay and the pages; none of them is fixed yet.

- [ ] **23. Rooms per network, coarser IPv6 unit:** every connection can open
      a room, and an IPv6 /64 counts as one network with 64 connections.
      About 157 /64 networks fill the 10,000 rooms, and an ordinary /56 from
      a hoster has 256 of them; with `--max-rooms 500` eight IPv4 addresses
      are enough. New pairings then get close code 4003.
      - Decided: limit the rooms a network may hold open, and let the operator
        set that number with an option of its own (command line and
        environment variable, like `--max-rooms`).
      - Proposed default: 1/50 of `--max-rooms`, i.e. 10 at 500 and 200 at
        10,000. In the LAN the 64 connections are reached first, so nothing
        changes there. All people behind one address share the number.
      - Proposed for IPv6: keep the limits per /64 and add higher ones for
        the /56 around it. Nothing coarser, because mobile carriers give
        every phone a /64 of its own.
- [ ] **25. Limits before the WebSocket upgrade:** admission only covers
      `/ws`. Plain HTTP connections are not counted per network, and the HTTP
      server has no timer, so no timeout for reading request headers: idle or
      trickling connections (Slowloris) can use up the file descriptors of a
      server that faces the internet without a proxy. Add a header timeout
      and count connections per network at accept.
- [ ] **26. One address, one limit:** people behind the same address (carrier
      NAT, an office) share the 64 connections and the attempt budget, so one
      of them can keep the others out (429). A deliberate trade-off; an idea
      would be to give a connection that shows a valid pairing proof of a
      living room priority over one that opens a new room.
- [ ] **27. Replay and redirection by the server:** the receiver remembers
      only the last 200 message IDs, and only in memory, so a server can show
      an old message again after a reload. The ciphertext binds neither
      sender nor receiver, so a message for one device can be delivered to
      another, and an old `rekey` frame can be replayed to send a device to a
      dead room. Put sender, receiver and a counter into the sealed header
      and reject what does not fit.
- [ ] **28. Sizes and timing are visible:** the server and anyone on the
      line see how large messages are and when they go, and compression makes
      the size tell how compressible a text is. Padding to size classes
      would hide that at the cost of volume.
- [ ] **29. Devices verify the host themselves:** a room that everyone left
      is gone with its host claim, so a device holding the key can open it
      again as the host. The server cannot prevent that for good; the host
      would have to sign what it sends, with its public key in the QR code.
- [ ] **30. Squatting an empty room:** who knows only the session ID can open
      an empty room with a wrong pairing proof and keep the real devices out
      for as long as it stays connected (they retry and get in afterwards).
      Could be closed by deriving the session ID from the key, so the server
      can check the proof against the ID.
- [ ] **31. `connect-src` allows any WebSocket host:** the CSP says `ws: wss:`,
      so injected code could send data anywhere. Narrow it to the page's own
      address; check first whether every supported browser counts the page's
      own WebSocket address as `'self'`.
- [ ] **32. Check the `Host` header:** without it, a website can use DNS
      rebinding to read `/api/info` and learn the LAN addresses and interface
      names of the PC.
- [ ] **33. Removed devices beyond 64:** the server remembers at most 64
      removed device IDs per room; a device denied after that can knock
      again under the same ID.
- [ ] **34. The mDNS name can be answered by anyone in the LAN:** a device
      that follows a code with `qrclip.local` may reach another machine,
      whose page then reads the key from the URL. The same class as tampering
      over plain HTTP, and solved by the same thing, HTTPS (item 5).
- [ ] **36. Endless message of empty fragments:** a message may come in any
      number of fragments, and empty ones never reach its size limit. Until
      it is complete the server does not see it, so it is charged to no
      budget; only the idle timeout ends the connection after 75 s, and a new
      one can go on. Count the bytes on the connection itself, which needs
      the server's own accept loop, as item 25 does.
- [ ] **37. Slow transfers behind one address over the budget:** when sender
      and receiver share an address (two devices in one home, server on the
      internet), every part overdraws the budget for a moment, and just then
      the receiver's confirmation arrives and is dropped. The sender repeats
      the part after 20 s, so the transfer takes about three times as long as
      the budget asks for. Let small frames pass during a hold-off, paid from
      the leniency instead of the budget.
