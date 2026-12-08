// Uebertragung in Teilen: Ausgang mit begrenzter Zahl unbestaetigter Teile
// (sonst laeuft die Warteschlange des Servers fuer den Empfaenger ueber und er
// verwirft Nachrichten) und Eingang, der Teile wieder zusammensetzt.

import { MAX_BYTES, MAX_PARTS, concatBytes, fileMeta } from "./codec.js";

/** Gleichzeitig unbestaetigte Teile; klein genug fuer die Server-Warteschlange. */
const WINDOW = 4;
/** Ohne Fortschritt so lange warten, bis erneut gesendet wird. */
const RESEND_MS = 20000;
/** Gleichzeitig halb empfangene Nachrichten; die aelteste wird verworfen. */
const MAX_INCOMPLETE = 4;
const SEEN_LIMIT = 200;

/**
 * Haelt eigene Nachrichten, bis der Empfaenger sie vollstaendig gemeldet hat
 * ("done"). Bestaetigte Teile ("ack") steuern nur das Sendefenster: Laedt der
 * Empfaenger zwischendurch neu, fehlen ihm bestaetigte Teile, und ohne "done"
 * wird die ganze Nachricht erneut gesendet. Nachrichten gehen so nicht
 * verloren, solange die Seite des Senders offen bleibt.
 */
export class Outbox {
  #queue = [];
  #send;
  #busy;
  #timer = null;

  /**
   * send(header, body) verschickt einen Teil und liefert false, wenn gerade
   * niemand erreichbar ist; busy() meldet, ob noch Daten im Socket-Puffer liegen.
   */
  constructor(send, busy) {
    this.#send = send;
    this.#busy = busy;
  }

  /** file = { name, type } bei Dateien, sonst null; reist im Kopf des ersten Teils mit. */
  add(id, z, parts, file = null) {
    this.#queue.push({ id, z, parts, file, sent: new Set(), acked: new Set() });
    this.pump();
  }

  /** Verbucht die Bestaetigung eines Teils; liefert den Fortschritt oder null. */
  ack(id, i) {
    const msg = this.#find(id);
    if (!msg || !Number.isInteger(i) || i < 0 || i >= msg.parts.length) return null;
    msg.acked.add(i);
    this.pump();
    return { id, acked: msg.acked.size, total: msg.parts.length };
  }

  /** Empfaenger hat die Nachricht vollstaendig; liefert true, wenn sie noch offen war. */
  done(id) {
    const msg = this.#find(id);
    if (!msg) return false;
    this.#queue.splice(this.#queue.indexOf(msg), 1);
    this.pump();
    return true;
  }

  /** Alles Unbestaetigte erneut senden, z. B. weil die Gegenstelle neu verbunden ist. */
  resend() {
    for (const msg of this.#queue) msg.sent.clear();
    this.pump();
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
        if (i === 0 && msg.file) header.f = msg.file;
        if (!this.#send(header, msg.parts[i])) {
          this.#arm(false);
          return;
        }
        msg.sent.add(i);
        inFlight++;
      }
    }
    this.#arm(this.#queue.length > 0);
  }

  #find(id) {
    return this.#queue.find((m) => m.id === id);
  }

  /** Startet die Wartezeit neu; jeder Fortschritt verschiebt das erneute Senden. */
  #arm(active) {
    clearTimeout(this.#timer);
    this.#timer = active ? setTimeout(() => this.#onTimeout(), RESEND_MS) : null;
  }

  #onTimeout() {
    // Langsame Leitung: Daten sind noch unterwegs, kein Grund zum Wiederholen.
    if (this.#busy()) {
      this.#arm(true);
      return;
    }
    for (const msg of this.#queue) {
      // Alles bestaetigt, aber nie vollstaendig gemeldet: Empfaenger hat Teile verloren.
      if (msg.acked.size === msg.parts.length) msg.acked.clear();
      msg.sent.clear();
    }
    this.pump();
  }
}

export class Inbox {
  #incomplete = new Map();
  #seen = new Set();

  /**
   * Nimmt einen Teil an. message.file ist { name, type } bei Dateien, sonst
   * null. Liefert { done: true, message } beim letzten fehlenden
   * Teil, { done: true } fuer bereits vollstaendige Nachrichten (der Sender hat
   * das "done" nicht erhalten), sonst { done: false }.
   */
  accept(header, body) {
    const { id, i, n, z } = header;
    const partial = { done: false };
    if (!Number.isInteger(n) || n < 1 || n > MAX_PARTS) return partial;
    if (!Number.isInteger(i) || i < 0 || i >= n || typeof z !== "boolean") return partial;
    // Schutz gegen erneut eingespielte (Replay) oder doppelt zugestellte Nachrichten.
    if (this.#seen.has(id)) return { done: true };

    let entry = this.#incomplete.get(id);
    if (!entry) {
      if (this.#incomplete.size >= MAX_INCOMPLETE) {
        this.#incomplete.delete(this.#incomplete.keys().next().value);
      }
      entry = { n, z, parts: new Array(n), have: 0, size: 0, file: null };
      this.#incomplete.set(id, entry);
    }
    if (entry.n !== n || entry.z !== z || entry.parts[i]) return partial;
    entry.parts[i] = body.slice();
    if (i === 0) entry.file = fileMeta(header.f);
    entry.have++;
    entry.size += body.length;
    if (entry.size > MAX_BYTES) {
      this.#incomplete.delete(id);
      return partial;
    }
    if (entry.have < n) return partial;

    this.#incomplete.delete(id);
    this.#remember(id);
    return { done: true, message: { id, z, file: entry.file, bytes: concatBytes(entry.parts) } };
  }

  #remember(id) {
    this.#seen.add(id);
    if (this.#seen.size > SEEN_LIMIT) this.#seen.delete(this.#seen.values().next().value);
  }
}
