// Verschluesselter Kanal zu den anderen Geraeten einer Kopplung ueber den
// WebSocket-Relay. Verbindet sich selbststaendig neu (Smartphones trennen
// Verbindungen beim Sperren des Bildschirms).

import { keyBytesOf, open, randomId, seal } from "./crypto.js";

// Muss unter dem Nachrichtenlimit des Servers (512 KiB) bleiben.
const MAX_FRAME_CHARS = 500 * 1024;
const RETRY_MIN_MS = 1000;
const RETRY_MAX_MS = 10000;
const SEEN_LIMIT = 200;

export class TextTooLongError extends Error {}

/**
 * Ereignisse:
 *  - "state" { online: bool }   Verbindung zum Server
 *  - "peers" { count: number }  Anzahl anderer Geraete in der Kopplung
 *  - "text"  { id, text }       empfangener Text (bereits bestaetigt)
 *  - "ack"   { id }             eigener Text ist angekommen
 */
export class Channel extends EventTarget {
  #pairing;
  #key;
  #ws = null;
  #retryMs = RETRY_MIN_MS;
  #retryTimer = null;
  #closed = false;
  #seen = new Set();

  constructor(pairing) {
    super();
    this.#pairing = pairing;
    this.#key = keyBytesOf(pairing);
    document.addEventListener("visibilitychange", () => {
      if (document.visibilityState === "visible") this.#reconnectNow();
    });
  }

  connect() {
    this.#closed = false;
    const scheme = location.protocol === "https:" ? "wss:" : "ws:";
    const ws = new WebSocket(`${scheme}//${location.host}/ws/${this.#pairing.sid}`);
    this.#ws = ws;
    ws.onopen = () => {
      this.#retryMs = RETRY_MIN_MS;
      this.#emit("state", { online: true });
    };
    ws.onmessage = (event) => this.#handleServerEvent(event.data);
    ws.onclose = () => {
      if (this.#ws !== ws) return;
      this.#ws = null;
      this.#emit("state", { online: false });
      this.#emit("peers", { count: 0 });
      this.#scheduleReconnect();
    };
  }

  close() {
    this.#closed = true;
    clearTimeout(this.#retryTimer);
    this.#ws?.close();
    this.#ws = null;
  }

  /** Sendet Text verschluesselt; liefert die Nachrichten-ID oder null ohne Verbindung. */
  sendText(text) {
    const id = randomId();
    return this.#send({ t: "text", id, v: text }) ? id : null;
  }

  #send(payload) {
    if (this.#ws?.readyState !== WebSocket.OPEN) return false;
    const frame = seal(this.#key, payload);
    if (frame.length > MAX_FRAME_CHARS) throw new TextTooLongError();
    this.#ws.send(frame);
    return true;
  }

  #handleServerEvent(raw) {
    let event;
    try {
      event = JSON.parse(raw);
    } catch {
      return;
    }
    if (event.type === "peers") this.#emit("peers", { count: event.count });
    if (event.type === "msg") this.#handlePayload(open(this.#key, event.data));
  }

  #handlePayload(payload) {
    // Nicht entschluesselbar = fremder oder manipulierter Inhalt: ignorieren.
    if (!payload || typeof payload.id !== "string") return;
    if (payload.t === "ack") {
      this.#emit("ack", { id: payload.id });
      return;
    }
    if (payload.t !== "text" || typeof payload.v !== "string") return;
    this.#send({ t: "ack", id: payload.id });
    // Schutz gegen erneut eingespielte (Replay) oder doppelt zugestellte Nachrichten.
    if (this.#seen.has(payload.id)) return;
    this.#remember(payload.id);
    this.#emit("text", { id: payload.id, text: payload.v });
  }

  #remember(id) {
    this.#seen.add(id);
    if (this.#seen.size > SEEN_LIMIT) this.#seen.delete(this.#seen.values().next().value);
  }

  #scheduleReconnect() {
    if (this.#closed) return;
    clearTimeout(this.#retryTimer);
    this.#retryTimer = setTimeout(() => this.connect(), this.#retryMs);
    this.#retryMs = Math.min(this.#retryMs * 2, RETRY_MAX_MS);
  }

  #reconnectNow() {
    if (this.#closed || this.#ws) return;
    clearTimeout(this.#retryTimer);
    this.connect();
  }

  #emit(type, detail) {
    this.dispatchEvent(new CustomEvent(type, { detail }));
  }
}
