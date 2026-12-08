# TODO

Ideen für spätere Erweiterungen, grob nach Nutzen sortiert.

- [ ] **Dateien und Fotos senden**, z. B. Foto vom Smartphone an den PC. Die
      Übertragung in Teilen ist schon vorhanden; nötig sind ein Nachrichtentyp
      mit Dateiname und MIME-Typ, eine Dateiauswahl und am PC ein Download per
      Blob-URL. Bilder ggf. als Vorschau anzeigen.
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
