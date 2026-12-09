# TODO

Ideen für spätere Erweiterungen, grob nach Nutzen sortiert.

- [ ] **Alle Code-Kommentare auf Englisch:** Rust und JS, einschließlich
      Doc-Kommentaren und Test-Namen/-Meldungen. Dabei die Konvention in
      CLAUDE.md anpassen (bisher: Kommentare und Rust-Strings deutsch in ASCII).

- [ ] **Anklopfen:** Scannt ein Smartphone eine volle Kopplung, zeigt es
      „Warte auf Freigabe am PC …“, und am PC erscheint „Weiteres Gerät möchte
      beitreten · Zulassen“. Ein Klick erhöht die Gruppe und lässt es herein,
      ohne dass vorher jemand „+ Gerät hinzufügen“ wählen muss. Bewusst ohne
      Offline-Zustellung: Nachrichten gehen nur an Geräte der laufenden Sitzung.

- [ ] **Auto-Kopieren nachholen:** Kommt ein Text an, während der PC-Tab im
      Hintergrund ist, beim nächsten Fokus in die Zwischenablage legen. Dazu ein
      Zähler im Tab-Titel, z. B. „(1) QR-Clip“.
- [ ] **Strg+V am PC sendet direkt**, ohne vorher ins Eingabefeld zu klicken
      (abschaltbar).
- [ ] **Schlüsselwechsel:** neue Kopplung mit neuem Schlüssel, ohne dass das
      Smartphone neu scannen muss (neuen Schlüssel über den bestehenden Kanal
      übergeben).
- [ ] **HTTPS direkt im Server** (rustls) oder Anleitung für einen
      Reverse-Proxy. Damit gingen `navigator.clipboard` und eine installierbare
      Web-App mit „Teilen → QR-Clip“ (Web Share Target) auf dem Smartphone.
- [ ] **Verbindungslimit pro IP-Adresse** im Server.
- [ ] **Wartende Texte abbrechen:** Button am Verlaufseintrag, um einen noch
      nicht zugestellten Text aus der Warteschlange zu nehmen.
