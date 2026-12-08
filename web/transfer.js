// Uebertragung in Teilen: Ausgang mit begrenzter Zahl unbestaetigter Teile
// (sonst laeuft die Warteschlange des Servers fuer den Empfaenger ueber und er
// verwirft Nachrichten) und Eingang, der Teile wieder zusammensetzt.

import { MAX_PARTS, MAX_TEXT_BYTES, concatBytes } from "./codec.js";

/** Gleichzeitig unbestaetigte Teile; klein genug fuer die Server-Warteschlange. */
const WINDOW = 4;
/** Gleichzeitig halb empfangene Nachrichten; die aelteste wird verworfen. */
const MAX_INCOMPLETE = 4;
const SEEN_LIMIT = 200;

export class Outbox {
  #queue = [];
  #send;

  /** send(header, body) verschickt einen Teil und liefert false ohne Verbindung. */
  constructor(send) {
    this.#send = send;
  }

  add(id, z, parts) {
    this.#queue.push({ id, z, parts, sent: new Set(), acked: new Set() });
    this.pump();
  }

  /** Verbucht die Bestaetigung eines Teils; liefert den Fortschritt oder null. */
  ack(id, i) {
    const msg = this.#queue.find((m) => m.id === id);
    if (!msg || !Number.isInteger(i) || i < 0 || i >= msg.parts.length) return null;
    msg.acked.add(i);
    const done = msg.acked.size === msg.parts.length;
    if (done) this.#queue.splice(this.#queue.indexOf(msg), 1);
    this.pump();
    return { id, done, acked: msg.acked.size, total: msg.parts.length };
  }

  /** Verschickt Teile der Reihe nach, solange das Fenster es erlaubt. */
  pump() {
    let inFlight = 0;
    for (const msg of this.#queue) {
      for (const i of msg.sent) if (!msg.acked.has(i)) inFlight++;
    }
    for (const msg of this.#queue) {
      for (let i = 0; i < msg.parts.length && inFlight < WINDOW; i++) {
        if (msg.sent.has(i) || msg.acked.has(i)) continue;
        const header = { t: "part", id: msg.id, i, n: msg.parts.length, z: msg.z };
        if (!this.#send(header, msg.parts[i])) return;
        msg.sent.add(i);
        inFlight++;
      }
    }
  }
}

export class Inbox {
  #incomplete = new Map();
  #seen = new Set();

  /**
   * Nimmt einen Teil an. Liefert { id, z, bytes }, sobald die Nachricht
   * vollstaendig ist, sonst null (auch fuer Duplikate und ungueltige Teile).
   */
  accept(header, body) {
    const { id, i, n, z } = header;
    if (!Number.isInteger(n) || n < 1 || n > MAX_PARTS) return null;
    if (!Number.isInteger(i) || i < 0 || i >= n || typeof z !== "boolean") return null;
    // Schutz gegen erneut eingespielte (Replay) oder doppelt zugestellte Nachrichten.
    if (this.#seen.has(id)) return null;

    let entry = this.#incomplete.get(id);
    if (!entry) {
      if (this.#incomplete.size >= MAX_INCOMPLETE) {
        this.#incomplete.delete(this.#incomplete.keys().next().value);
      }
      entry = { n, z, parts: new Array(n), have: 0, size: 0 };
      this.#incomplete.set(id, entry);
    }
    if (entry.n !== n || entry.z !== z || entry.parts[i]) return null;
    entry.parts[i] = body.slice();
    entry.have++;
    entry.size += body.length;
    if (entry.size > MAX_TEXT_BYTES) {
      this.#incomplete.delete(id);
      return null;
    }
    if (entry.have < n) return null;

    this.#incomplete.delete(id);
    this.#remember(id);
    return { id, z, bytes: concatBytes(entry.parts) };
  }

  #remember(id) {
    this.#seen.add(id);
    if (this.#seen.size > SEEN_LIMIT) this.#seen.delete(this.#seen.values().next().value);
  }
}
