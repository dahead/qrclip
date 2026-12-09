// Verschluesselter Kanal zu den anderen Geraeten einer Kopplung ueber den
// WebSocket-Relay. Verbindet sich selbststaendig neu (Smartphones trennen
// Verbindungen beim Sperren des Bildschirms).

import { decodeBytes, encodeFile, encodeText, fileBlob, splitParts } from "./codec.js";
import { keyBytesOf, open, randomId, seal } from "./crypto.js";
import { Inbox, Outbox } from "./transfer.js";

// Muss unter dem Nachrichtenlimit des Servers (1 MiB) bleiben.
const MAX_FRAME_CHARS = 1000 * 1024;
const RETRY_MIN_MS = 1000;
const RETRY_MAX_MS = 10000;
// Nach so langer Sperre ist die alte Verbindung oft tot, ohne dass der Browser
// es schon gemerkt hat; dann lieber sofort neu verbinden.
const STALE_AFTER_HIDDEN_MS = 30000;
// Schliesscodes des Servers.
const CLOSE_REPLACED = 4001;
const CLOSE_ROOM_FULL = 4002;

/**
 * Der PC, der den QR-Code zeigt, verbindet sich als Gastgeber (host) und legt
 * die Gruppengroesse fest (capacity, einschliesslich ihm selbst). Der Server
 * leitet sternfoermig weiter: Smartphones erreichen nur den Gastgeber.
 *
 * Ereignisse:
 *  - "state" { online, blocked } Verbindung zum Server; blocked ist null,
 *                               "full" (Kopplung ist voll) oder
 *                               "replaced" (in einem anderen Tab geoeffnet)
 *  - "peers" { count, devices } erreichbare Geraete (Geraete-IDs)
 *  - "text"  { id, from, text }  empfangener Text (bereits bestaetigt)
 *  - "file"  { id, from, name, type, blob }  empfangene Datei (bereits bestaetigt)
 *  - "progress" { id, acked, total }  Teile eines eigenen Textes angekommen
 *  - "delivery" { id, delivered, total }  so viele Zielgeraete haben ihn vollstaendig
 *  - "ack"   { id }             eigener Text ist bei allen Zielgeraeten angekommen
 *  - "error" { file }           Empfangenes war nicht lesbar (file: war eine Datei)
 */
export class Channel extends EventTarget {
  #pairing;
  #deviceId;
  #host;
  #capacity;
  #key;
  #ws = null;
  #retryMs = RETRY_MIN_MS;
  #retryTimer = null;
  #closed = false;
  #blocked = null;
  #hiddenAt = 0;
  #inbox = new Inbox();
  #outbox = new Outbox(
    (device, header, body) => this.#send(header, body, device),
    () => (this.#ws?.bufferedAmount ?? 0) > 0,
  );

  constructor(pairing, deviceId, { host = false, capacity = 2 } = {}) {
    super();
    this.#pairing = pairing;
    this.#deviceId = deviceId;
    this.#host = host;
    this.#capacity = capacity;
    this.#key = keyBytesOf(pairing);
    document.addEventListener("visibilitychange", () => {
      if (document.visibilityState === "hidden") {
        this.#hiddenAt = Date.now();
        return;
      }
      const stale = this.#hiddenAt > 0 && Date.now() - this.#hiddenAt > STALE_AFTER_HIDDEN_MS;
      this.#reconnectNow(stale);
    });
  }

  connect() {
    this.#closed = false;
    const scheme = location.protocol === "https:" ? "wss:" : "ws:";
    const role = this.#host ? `&h=1&c=${this.#capacity}` : "";
    const ws = new WebSocket(`${scheme}//${location.host}/ws/${this.#pairing.sid}?d=${this.#deviceId}${role}`);
    this.#ws = ws;
    ws.onopen = () => {
      this.#retryMs = RETRY_MIN_MS;
      this.#emitState(true);
    };
    ws.onmessage = (event) => this.#handleServerEvent(event.data);
    ws.onclose = (event) => {
      if (this.#ws !== ws) return;
      this.#ws = null;
      if (event.code === CLOSE_ROOM_FULL) this.#blocked = "full";
      if (event.code === CLOSE_REPLACED) this.#blocked = "replaced";
      this.#lost();
      // Kein Wiederverbinden nach "ersetzt", sonst verdraengen sich zwei Tabs
      // desselben Geraets endlos; erst wenn dieser Tab wieder sichtbar wird.
      if (this.#blocked !== "replaced") this.#scheduleReconnect();
    };
  }

  close() {
    this.#closed = true;
    clearTimeout(this.#retryTimer);
    this.#ws?.close();
    this.#ws = null;
  }

  /** Nur fuer den Gastgeber: so viele Geraete (mit ihm selbst) duerfen in die Kopplung. */
  setCapacity(capacity) {
    this.#capacity = capacity;
    // Ohne Verbindung genuegt der Wert in der Adresse des naechsten Verbindungsaufbaus.
    if (this.#ws?.readyState === WebSocket.OPEN) {
      this.#ws.send(JSON.stringify({ type: "capacity", n: capacity }));
    }
  }

  /**
   * Sendet Text verschluesselt (bei Bedarf komprimiert und in Teilen) und
   * liefert die Nachrichten-ID. Ohne Gegenstelle wird er zurueckgehalten und
   * gesendet, sobald sie verbunden ist. Wirft TooLargeError bei zu langem Text.
   */
  async sendText(text) {
    const { z, bytes } = await encodeText(text);
    const id = randomId();
    this.#outbox.add(id, z, splitParts(bytes));
    return id;
  }

  /** Wie sendText, fuer eine Datei (File); Name und Typ reisen verschluesselt mit. */
  async sendFile(file) {
    const { z, bytes, file: meta } = await encodeFile(file);
    const id = randomId();
    this.#outbox.add(id, z, splitParts(bytes), meta);
    return id;
  }

  /** Verschickt verschluesselt an ein Geraet (Geraete-ID). */
  #send(header, body, to) {
    if (this.#ws?.readyState !== WebSocket.OPEN) return false;
    const frame = seal(this.#key, header, body);
    // Teile sind so bemessen, dass das nie passiert; Schutz gegen stilles Verwerfen.
    if (frame.length > MAX_FRAME_CHARS) throw new RangeError("Frame zu gross");
    this.#ws.send(`${to}:${frame}`);
    return true;
  }

  #handleServerEvent(raw) {
    let event;
    try {
      event = JSON.parse(raw);
    } catch {
      return;
    }
    if (event.type === "peers") this.#setPeers(Array.isArray(event.devices) ? event.devices : []);
    if (event.type === "msg" && typeof event.from === "string") {
      this.#handlePayload(event.from, open(this.#key, event.data));
    }
  }

  async #handlePayload(from, opened) {
    // Nicht entschluesselbar = fremder oder manipulierter Inhalt: ignorieren.
    const header = opened?.header;
    if (!header || typeof header.id !== "string") return;
    if (header.t === "ack") {
      const progress = this.#outbox.ack(header.id, header.i, from);
      if (progress) this.#emit("progress", progress);
      return;
    }
    if (header.t === "done") {
      const delivery = this.#outbox.done(header.id, from);
      if (!delivery) return;
      this.#emit("delivery", delivery);
      if (delivery.delivered === delivery.total) this.#emit("ack", { id: header.id });
      return;
    }
    if (header.t !== "part" || !Number.isInteger(header.i)) return;
    // Immer bestaetigen, auch Duplikate: die erste Bestaetigung kann verloren sein.
    this.#send({ t: "ack", id: header.id, i: header.i }, undefined, from);
    const { done, message } = this.#inbox.accept(header, opened.body);
    if (done) this.#send({ t: "done", id: header.id }, undefined, from);
    if (!message) return;
    const raw = await decodeBytes(message.bytes, message.z);
    if (raw === null) this.#emit("error", { file: Boolean(message.file) });
    else if (message.file) this.#emit("file", { id: message.id, from, ...message.file, blob: fileBlob(raw, message.file) });
    else this.#emit("text", { id: message.id, from, text: new TextDecoder().decode(raw) });
  }

  #setPeers(devices) {
    // Eine Geraeteliste schickt der Server nur, wenn er uns aufgenommen hat.
    if (this.#blocked && this.#ws) {
      this.#blocked = null;
      this.#emitState(true);
    }
    this.#emit("peers", { count: devices.length, devices });
    this.#outbox.setDevices(devices);
  }

  #lost() {
    this.#emitState(false);
    this.#setPeers([]);
  }

  #scheduleReconnect() {
    if (this.#closed) return;
    clearTimeout(this.#retryTimer);
    this.#retryTimer = setTimeout(() => this.connect(), this.#retryMs);
    this.#retryMs = Math.min(this.#retryMs * 2, RETRY_MAX_MS);
  }

  #reconnectNow(force) {
    if (this.#closed) return;
    if (this.#ws) {
      if (!force) return;
      // Alte Verbindung verwerfen; ihr onclose wird ignoriert.
      const old = this.#ws;
      this.#ws = null;
      old.close();
      this.#lost();
    }
    clearTimeout(this.#retryTimer);
    this.connect();
  }

  #emitState(online) {
    this.#emit("state", { online, blocked: this.#blocked });
  }

  #emit(type, detail) {
    this.dispatchEvent(new CustomEvent(type, { detail }));
  }
}
