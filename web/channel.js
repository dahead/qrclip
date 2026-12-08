// Verschluesselter Kanal zu den anderen Geraeten einer Kopplung ueber den
// WebSocket-Relay. Verbindet sich selbststaendig neu (Smartphones trennen
// Verbindungen beim Sperren des Bildschirms).

import { decodeText, encodeText, splitParts } from "./codec.js";
import { keyBytesOf, open, randomId, seal } from "./crypto.js";
import { Inbox, Outbox } from "./transfer.js";

// Muss unter dem Nachrichtenlimit des Servers (1 MiB) bleiben.
const MAX_FRAME_CHARS = 1000 * 1024;
const RETRY_MIN_MS = 1000;
const RETRY_MAX_MS = 10000;

/**
 * Ereignisse:
 *  - "state" { online: bool }   Verbindung zum Server
 *  - "peers" { count: number }  Anzahl anderer Geraete in der Kopplung
 *  - "text"  { id, text }       empfangener Text (bereits bestaetigt)
 *  - "progress" { id, acked, total }  Teile eines eigenen Textes angekommen
 *  - "ack"   { id }             eigener Text ist vollstaendig angekommen
 *  - "error" { message }        empfangener Text war nicht lesbar
 */
export class Channel extends EventTarget {
  #pairing;
  #key;
  #ws = null;
  #retryMs = RETRY_MIN_MS;
  #retryTimer = null;
  #closed = false;
  #inbox = new Inbox();
  #outbox = new Outbox((header, body) => this.#send(header, body));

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

  /**
   * Sendet Text verschluesselt (bei Bedarf komprimiert und in Teilen).
   * Liefert die Nachrichten-ID oder null ohne Verbindung; wirft
   * TextTooLongError bei zu langem Text.
   */
  async sendText(text) {
    const { z, bytes } = await encodeText(text);
    if (this.#ws?.readyState !== WebSocket.OPEN) return null;
    const id = randomId();
    this.#outbox.add(id, z, splitParts(bytes));
    return id;
  }

  #send(header, body) {
    if (this.#ws?.readyState !== WebSocket.OPEN) return false;
    const frame = seal(this.#key, header, body);
    // Teile sind so bemessen, dass das nie passiert; Schutz gegen stilles Verwerfen.
    if (frame.length > MAX_FRAME_CHARS) throw new RangeError("Frame zu gross");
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

  async #handlePayload(opened) {
    // Nicht entschluesselbar = fremder oder manipulierter Inhalt: ignorieren.
    const header = opened?.header;
    if (!header || typeof header.id !== "string") return;
    if (header.t === "ack") {
      const progress = this.#outbox.ack(header.id, header.i);
      if (!progress) return;
      this.#emit("progress", progress);
      if (progress.done) this.#emit("ack", { id: header.id });
      return;
    }
    if (header.t !== "part" || !Number.isInteger(header.i)) return;
    // Immer bestaetigen, auch Duplikate: die erste Bestaetigung kann verloren sein.
    this.#send({ t: "ack", id: header.id, i: header.i });
    const complete = this.#inbox.accept(header, opened.body);
    if (!complete) return;
    const text = await decodeText(complete.bytes, complete.z);
    if (text === null) this.#emit("error", { message: "Empfangener Text konnte nicht gelesen werden." });
    else this.#emit("text", { id: complete.id, text });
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
