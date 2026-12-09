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
 * Haelt eigene Nachrichten, bis jedes Zielgeraet sie vollstaendig gemeldet hat
 * ("done"). Bestaetigte Teile ("ack") steuern nur das Sendefenster, das je
 * Geraet gilt (der Server puffert je Geraet): Laedt ein Empfaenger
 * zwischendurch neu, fehlen ihm bestaetigte Teile, und ohne "done" bekommt er
 * die ganze Nachricht erneut. Ziel sind alle Geraete, die in dieser Sitzung
 * schon da waren: ein Smartphone, dessen Bildschirm gerade gesperrt ist, bekommt
 * die Nachricht, sobald es mit derselben Geraete-ID zurueck ist, solange die
 * Seite des Senders offen bleibt.
 */
export class Outbox {
  #queue = [];
  #devices = [];
  #members = new Set();
  #send;
  #busy;
  #timer = null;

  /**
   * send(device, header, body) verschickt einen Teil an ein Geraet und liefert
   * false, wenn gerade keine Verbindung besteht; busy() meldet, ob noch Daten
   * im Socket-Puffer liegen.
   */
  constructor(send, busy) {
    this.#send = send;
    this.#busy = busy;
  }

  /** file = { name, type } bei Dateien, sonst null; reist im Kopf des ersten Teils mit. */
  add(id, z, parts, file = null) {
    const msg = { id, z, parts, file, targets: null };
    this.#assignTargets(msg);
    this.#queue.push(msg);
    this.pump();
  }

  /**
   * Erreichbare Geraete haben sich geaendert. Unbestaetigtes an sie geht erneut
   * raus, denn ein zurueckgekehrtes Geraet kann Teile verloren haben.
   */
  setDevices(devices) {
    this.#devices = devices;
    for (const device of devices) this.#members.add(device);
    for (const msg of this.#queue) {
      this.#assignTargets(msg);
      for (const device of devices) msg.targets?.get(device)?.sent.clear();
    }
    this.pump();
  }

  /** Verbucht die Bestaetigung eines Teils; liefert den Fortschritt oder null. */
  ack(id, i, from) {
    const msg = this.#find(id);
    const target = msg?.targets?.get(from);
    if (!target || !Number.isInteger(i) || i < 0 || i >= msg.parts.length) return null;
    target.acked.add(i);
    this.pump();
    let acked = 0;
    for (const t of msg.targets.values()) acked += t.done ? msg.parts.length : t.acked.size;
    return { id, acked, total: msg.parts.length * msg.targets.size };
  }

  /**
   * Ein Geraet hat die Nachricht vollstaendig. Liefert { id, delivered, total }
   * oder null, wenn das schon bekannt war; delivered === total heisst: fertig.
   */
  done(id, from) {
    const msg = this.#find(id);
    const target = msg?.targets?.get(from);
    if (!target || target.done) return null;
    target.done = true;
    const total = msg.targets.size;
    const delivered = [...msg.targets.values()].filter((t) => t.done).length;
    if (delivered === total) this.#queue.splice(this.#queue.indexOf(msg), 1);
    this.pump();
    return { id, delivered, total };
  }

  /** Verschickt Teile der Reihe nach, solange das Fenster des jeweiligen Geraets es erlaubt. */
  pump() {
    for (const device of this.#devices) {
      const open = this.#queue
        .map((msg) => ({ msg, target: msg.targets?.get(device) }))
        .filter(({ target }) => target && !target.done);
      let inFlight = 0;
      for (const { target } of open) {
        for (const i of target.sent) if (!target.acked.has(i)) inFlight++;
      }
      for (const { msg, target } of open) {
        for (let i = 0; i < msg.parts.length && inFlight < WINDOW; i++) {
          if (target.sent.has(i) || target.acked.has(i)) continue;
          const header = { t: "part", id: msg.id, i, n: msg.parts.length, z: msg.z };
          if (i === 0 && msg.file) header.f = msg.file;
          if (!this.#send(device, header, msg.parts[i])) {
            this.#arm(false);
            return;
          }
          target.sent.add(i);
          inFlight++;
        }
      }
    }
    this.#arm(this.#queue.length > 0);
  }

  /** Ziele stehen fest, sobald es Teilnehmer gibt; vorher wartet die Nachricht. */
  #assignTargets(msg) {
    if (msg.targets || this.#members.size === 0) return;
    msg.targets = new Map([...this.#members].map((d) => [d, { sent: new Set(), acked: new Set(), done: false }]));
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
      for (const target of msg.targets?.values() ?? []) {
        if (target.done) continue;
        // Alles bestaetigt, aber nie vollstaendig gemeldet: Empfaenger hat Teile verloren.
        if (target.acked.size === msg.parts.length) target.acked.clear();
        target.sent.clear();
      }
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
