# TODO

Ideen für spätere Erweiterungen, grob nach Nutzen sortiert.

- [ ] **Erweiterter Modus (Gruppe):** Standard bleibt die 1:1-Kopplung. Am PC
      vor dem Anzeigen des QR-Codes wählbar: Teilnehmerzahl 2–8 (steckt in der
      Verbindungsadresse, damit der Server sie durchsetzt; der Schlüssel bleibt
      im Fragment). Anzeige „3 Geräte verbunden“ statt nur „verbunden“.
      Zustellung pro Gerät verfolgen („zugestellt an 2 von 3“): der Server
      meldet Geräte statt nur einer Anzahl, Bestätigungen tragen die
      Geräte-ID, und Geräte, die gerade offline sind, bekommen Nachrichten
      nachgereicht.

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
