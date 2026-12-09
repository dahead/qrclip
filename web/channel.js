// Encrypted channel to the other devices of a pairing via the WebSocket relay.
// Reconnects on its own, because phones drop connections when the screen locks.

import { decodeBytes, encodeFile, encodeText, fileBlob, splitParts } from "./codec.js";
import { keyBytesOf, open, randomId, seal } from "./crypto.js";
import { Inbox, Outbox } from "./transfer.js";

// Must stay below the server's message limit (1 MiB).
const MAX_FRAME_CHARS = 1000 * 1024;
const RETRY_MIN_MS = 1000;
const RETRY_MAX_MS = 10000;
// After being hidden this long the old socket is often dead without the
// browser having noticed, so reconnect right away.
const STALE_AFTER_HIDDEN_MS = 30000;
// Server close codes.
const CLOSE_REPLACED = 4001;
const CLOSE_ROOM_FULL = 4002;
const CLOSE_REMOVED = 4004;
const CLOSE_ENDED = 4005;
/** Close codes after which the server will not let this device back in. */
const BLOCKED_BY_CODE = new Map([
  [CLOSE_REPLACED, "replaced"],
  [CLOSE_ROOM_FULL, "full"],
  [CLOSE_REMOVED, "removed"],
  [CLOSE_ENDED, "ended"],
]);
/** How long ending the pairing waits for the server to confirm it. */
const END_TIMEOUT_MS = 1000;

/**
 * The PC showing the QR code connects as host and sets the group size
 * (capacity, including itself). The server relays as a star: phones reach
 * only the host.
 *
 * Events:
 *  - "state" { online, blocked } server connection; blocked is null,
 *                               "full" (pairing is full),
 *                               "replaced" (opened in another tab),
 *                               "removed" (the PC removed this device) or
 *                               "ended" (the PC ended the pairing)
 *  - "peers" { count, devices } reachable devices (device IDs)
 *  - "text"  { id, from, group, text }  received text (already acknowledged)
 *  - "file"  { id, from, group, name, type, blob }  received file (already acknowledged)
 *            group is { id, index, size }: the message's place among those
 *            sent together with it
 *  - "progress" { id, acked, total }  parts of an own text that arrived
 *  - "delivery" { id, delivered, total }  how many targets have it completely
 *  - "ack"   { id }             own text arrived at all targets
 *  - "error" { file }           something received was unreadable (file: it was a file)
 */
export class Channel extends EventTarget {
  #pairing;
  #deviceId;
  #host;
  #capacity;
  #removed;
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

  /** removed: device IDs the host removed earlier in this pairing. */
  constructor(pairing, deviceId, { host = false, capacity = 2, removed = [] } = {}) {
    super();
    this.#pairing = pairing;
    this.#deviceId = deviceId;
    this.#host = host;
    this.#capacity = capacity;
    this.#removed = new Set(removed);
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
      this.#blocked = BLOCKED_BY_CODE.get(event.code) ?? this.#blocked;
      this.#lost();
      // No reconnect after "replaced", otherwise two tabs of one device evict
      // each other forever; this tab reconnects once it becomes visible again.
      // "full" keeps retrying, so the phone gets in once the PC makes room.
      if (this.#blocked === null || this.#blocked === "full") this.#scheduleReconnect();
    };
  }

  close() {
    this.#closed = true;
    clearTimeout(this.#retryTimer);
    this.#ws?.close();
    this.#ws = null;
  }

  /** Host only: how many devices (including the host) may join the pairing. */
  setCapacity(capacity) {
    this.#capacity = capacity;
    // While offline, the URL of the next connection carries the value.
    this.#sendControl({ type: "capacity", n: capacity });
  }

  /**
   * Host only: the device is disconnected, refused from now on and no longer
   * waited for with pending messages.
   */
  removeDevice(device) {
    this.#removed.add(device);
    this.#sendControl({ type: "remove", device });
    for (const delivery of this.#outbox.forget(device)) this.#emitDelivery(delivery);
  }

  /**
   * Host only: disconnects every device and makes the connected phones forget
   * the pairing. Resolves once the server confirmed it by closing this
   * connection too, or after a short wait if it does not answer.
   */
  end() {
    this.#closed = true;
    clearTimeout(this.#retryTimer);
    const ws = this.#ws;
    if (ws?.readyState !== WebSocket.OPEN) return Promise.resolve();
    return new Promise((resolve) => {
      const timer = setTimeout(resolve, END_TIMEOUT_MS);
      ws.addEventListener("close", () => {
        clearTimeout(timer);
        resolve();
      });
      this.#sendControl({ type: "end" });
    });
  }

  /** Takes own messages that are not delivered yet out of the queue. */
  cancel(ids) {
    for (const id of ids) this.#outbox.cancel(id);
  }

  /**
   * Queues a text (empty for none) and files as one group and returns their
   * message IDs, the text's first. Without a peer they are held back and sent
   * once one connects. Name and type of a file travel encrypted along with it.
   * Throws TooLargeError before anything is queued, so a group never goes out
   * incomplete.
   */
  async send(text, files) {
    const encoded = [];
    if (text) encoded.push(await encodeText(text));
    for (const file of files) encoded.push(await encodeFile(file));
    const group = randomId();
    return encoded.map(({ z, bytes, file = null }, i) => {
      const id = randomId();
      this.#outbox.add(id, z, splitParts(bytes), { file, group: { id: group, i, n: encoded.length } });
      return id;
    });
  }

  #sendControl(frame) {
    if (this.#ws?.readyState === WebSocket.OPEN) this.#ws.send(JSON.stringify(frame));
  }

  #send(header, body, to) {
    if (this.#ws?.readyState !== WebSocket.OPEN) return false;
    const frame = seal(this.#key, header, body);
    // Parts are sized so this never happens; guards against the server silently dropping it.
    if (frame.length > MAX_FRAME_CHARS) throw new RangeError("frame too large");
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
    // Undecryptable means foreign or tampered content: ignore it.
    const header = opened?.header;
    if (!header || typeof header.id !== "string") return;
    if (header.t === "ack") {
      const progress = this.#outbox.ack(header.id, header.i, from);
      if (progress) this.#emit("progress", progress);
      return;
    }
    if (header.t === "done") {
      const delivery = this.#outbox.done(header.id, from);
      if (delivery) this.#emitDelivery(delivery);
      return;
    }
    if (header.t !== "part" || !Number.isInteger(header.i)) return;
    // Ack duplicates too: the first ack may have been lost.
    this.#send({ t: "ack", id: header.id, i: header.i }, undefined, from);
    const { done, message } = this.#inbox.accept(header, opened.body);
    if (done) this.#send({ t: "done", id: header.id }, undefined, from);
    if (!message) return;
    const raw = await decodeBytes(message.bytes, message.z);
    const { id, group } = message;
    if (raw === null) this.#emit("error", { file: Boolean(message.file) });
    else if (message.file) this.#emit("file", { id, from, group, ...message.file, blob: fileBlob(raw, message.file) });
    else this.#emit("text", { id, from, group, text: new TextDecoder().decode(raw) });
  }

  #emitDelivery(delivery) {
    this.#emit("delivery", delivery);
    if (delivery.delivered === delivery.total) this.#emit("ack", { id: delivery.id });
  }

  #setPeers(listed) {
    // The server only sends a device list once it has let us in.
    if (this.#blocked && this.#ws) {
      this.#blocked = null;
      this.#emitState(true);
    }
    // The server forgets removals when the room was empty in between, so a
    // removed device that slipped back in is removed again.
    const devices = listed.filter((device) => !this.#removed.has(device));
    for (const device of listed) if (this.#removed.has(device)) this.#sendControl({ type: "remove", device });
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
      // Its onclose is ignored because #ws no longer points to it.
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
