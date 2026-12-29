// Encrypted channel to the other devices of a pairing via the WebSocket relay.
// Reconnects on its own, because phones drop connections when the screen locks.

import { decodeBytes, encodeFile, encodeText, fileBlob, splitParts } from "./codec.js";
import { formatPairing, keyBytesOf, open, pairingProofOf, parsePairing, randomId, seal } from "./crypto.js";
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
const CLOSE_BUSY = 4003;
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
/** How long the host waits for phones to confirm a new key; a locked phone answers late. */
const HANDOVER_TIMEOUT_MS = 3000;
/** How long a device list that still lacks the devices moving along is held back. */
const REJOIN_GRACE_MS = 2000;

/**
 * The PC showing the QR code connects as host and sets the group size
 * (capacity, including itself). The server relays as a star: phones reach
 * only the host.
 *
 * Events:
 *  - "state" { online, blocked } server connection; blocked is null,
 *                               "full" (pairing is full),
 *                               "replaced" (opened in another tab),
 *                               "removed" (the PC removed this device),
 *                               "ended" (the PC ended the pairing) or
 *                               "knocking" (the pairing is full and the PC
 *                               is asked whether to let this device in)
 *  - "peers" { count, devices } reachable devices (device IDs)
 *  - "knocks" { devices }       host only: devices waiting to be let in
 *  - "pairing" { pairing }      phone only: the host handed over a new pairing,
 *                               which replaces the stored one from now on
 *  - "text"  { id, from, group, text }  received text (already acknowledged)
 *  - "file"  { id, from, group, name, type, blob }  received file (already acknowledged)
 *            group is { id, index, size }: the message's place among those
 *            sent together with it
 *  - "progress" { id, acked, total }  parts of an own text that arrived
 *  - "delivery" { id, delivered, total }  how many targets have it completely
 *  - "ack"   { id }             own text arrived at all targets
 *  - "forecast" { arrivals }    the server limits this sender's data volume:
 *                               arrivals is [{ id, at }], when each waiting
 *                               own message will about have arrived (ms
 *                               since the epoch)
 *  - "error" { file }           something received was unreadable (file: it was a file)
 */
export class Channel extends EventTarget {
  #pairing;
  #deviceId;
  #host;
  #hostSecret;
  #capacity;
  #knock;
  #removed;
  #key;
  #proof;
  #ws = null;
  #retryMs = RETRY_MIN_MS;
  #retryTimer = null;
  #closed = false;
  #blocked = null;
  #hiddenAt = 0;
  #reachable = [];
  // Host: the handover in progress as { id, waiting, confirmed, finish }.
  #handover = null;
  // Host: the socket of the pairing just left, ended once the new room stands.
  #retiring = null;
  // Phone: { pairing, host } to move to as soon as the host leaves this room.
  #successor = null;
  // After a move: { devices, listed, timer } while the devices moving along
  // are still on their way, so the page does not briefly look unpaired.
  #awaited = null;
  #inbox = new Inbox();
  #outbox = new Outbox(
    (device, header, body) => this.#send(header, body, device),
    () => (this.#ws?.bufferedAmount ?? 0) > 0,
  );

  /**
   * hostSecret: makes this the host; the server lets nobody else be the host
   *   of a room this secret claimed. null for a device that joins.
   * knock: the host is asked about devices that find the pairing full.
   * removed: device IDs the host removed earlier in this pairing.
   */
  constructor(pairing, deviceId, { hostSecret = null, capacity = 2, knock = false, removed = [] } = {}) {
    super();
    this.#pairing = pairing;
    this.#deviceId = deviceId;
    this.#host = hostSecret !== null;
    this.#hostSecret = hostSecret;
    this.#capacity = capacity;
    this.#knock = knock;
    this.#removed = new Set(removed);
    this.#key = keyBytesOf(pairing);
    this.#proof = pairingProofOf(pairing);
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
    const ws = new WebSocket(`${scheme}//${location.host}/ws/${this.#pairing.sid}?d=${this.#deviceId}`);
    this.#ws = ws;
    ws.onopen = () => {
      // The server lets nobody into a room before this. It is a frame and
      // not part of the URL, because proxies write URLs to their logs.
      const host = this.#host ? { secret: this.#hostSecret, capacity: this.#capacity, knock: this.#knock } : undefined;
      ws.send(JSON.stringify({ type: "hello", proof: this.#proof, host }));
      this.#emitState(true);
    };
    ws.onmessage = (event) => this.#handleServerEvent(event.data);
    ws.onclose = (event) => {
      if (this.#ws !== ws) return;
      this.#ws = null;
      // The host ends the old room once the new one stands.
      if (this.#successor) {
        this.#follow();
        return;
      }
      // Knocking ends with the connection; the next one starts over.
      const before = this.#blocked === "knocking" ? null : this.#blocked;
      this.#blocked = BLOCKED_BY_CODE.get(event.code) ?? before;
      this.#lost();
      // The old room may hold the very place the new one is waiting for.
      if (event.code === CLOSE_BUSY) this.#retireOldRoom();
      // A seat can become free at any moment, and somebody is waiting for it.
      if (event.code === CLOSE_ROOM_FULL) this.#retryMs = RETRY_MIN_MS;
      // No reconnect after "replaced", otherwise two tabs of one device evict
      // each other forever; this tab reconnects once it becomes visible again.
      // "full" keeps retrying, so the phone gets in once the PC makes room.
      if (this.#blocked === null || this.#blocked === "full") this.#scheduleReconnect();
    };
  }

  close() {
    this.#closed = true;
    clearTimeout(this.#retryTimer);
    clearTimeout(this.#awaited?.timer);
    this.#awaited = null;
    this.#successor = null;
    this.#ws?.close();
    this.#ws = null;
  }

  /** Host only: how many devices (including the host) may join the pairing. */
  setCapacity(capacity) {
    this.#capacity = capacity;
    // While offline, the next connection's hello carries the value.
    this.#sendControl({ type: "capacity", n: capacity });
  }

  /**
   * Host only: whether a device that finds the pairing full may wait and ask
   * to be let in. Turning it off sends the waiting devices away.
   */
  setKnocking(knock) {
    this.#knock = knock;
    this.#sendControl({ type: "knock", on: knock });
  }

  /**
   * Host only: lets a waiting device in. The server adds a seat for it, so
   * the capacity is one higher afterwards unless it was at its maximum.
   */
  admit(device) {
    this.#sendControl({ type: "admit", device });
  }

  /**
   * Host only: the device is disconnected, refused from now on and no longer
   * waited for with pending messages. Also turns down a waiting device.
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

  /**
   * Host only, first half of renewing the key: offers the new pairing to
   * every connected phone over the current, still encrypted channel. Resolves
   * with { offered, confirmed } (device IDs) once all of them confirmed or
   * the wait is over. A phone that got the offer follows on its own when the
   * host leaves, even if its confirmation was lost, so the host has to move
   * after this in any case.
   */
  handOver(pairing) {
    const offered = [...this.#reachable];
    const id = randomId();
    for (const device of offered) this.#send({ t: "rekey", id, p: formatPairing(pairing) }, undefined, device);
    return new Promise((resolve) => {
      const confirmed = [];
      const finish = () => {
        clearTimeout(timer);
        this.#handover = null;
        resolve({ offered, confirmed });
      };
      const timer = setTimeout(finish, HANDOVER_TIMEOUT_MS);
      this.#handover = { id, waiting: new Set(offered), confirmed, finish };
      if (offered.length === 0) finish();
    });
  }

  /**
   * Host only, second half: continues under the new pairing. Queued messages
   * and device IDs stay, so nothing is lost. followers are the devices
   * expected to arrive right behind.
   */
  moveTo(pairing, followers) {
    const old = this.#ws;
    this.#ws = null;
    if (old) {
      // Still open, so the phones do not see the host leave before the new room exists.
      old.onmessage = null;
      this.#retiring = old;
    }
    this.#adopt(pairing, followers);
  }

  /** Stops waiting for a device with pending messages, without locking it out. */
  forgetDevice(device) {
    for (const delivery of this.#outbox.forget(device)) this.#emitDelivery(delivery);
  }

  /** Takes own messages that are not delivered yet out of the queue. */
  cancel(ids) {
    for (const id of ids) this.#outbox.cancel(id);
    this.#emitForecast();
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
    const ids = encoded.map(({ z, bytes, file = null }, i) => {
      const id = randomId();
      this.#outbox.add(id, z, splitParts(bytes), { file, group: { id: group, i, n: encoded.length } });
      return id;
    });
    this.#emitForecast();
    return ids;
  }

  /** Nothing to say while the server does not limit this sender. */
  #emitForecast() {
    const arrivals = this.#outbox.forecast();
    if (arrivals.length > 0) this.#emit("forecast", { arrivals });
  }

  #sendControl(frame) {
    if (this.#ws?.readyState === WebSocket.OPEN) this.#ws.send(JSON.stringify(frame));
  }

  #send(header, body, to) {
    if (this.#ws?.readyState !== WebSocket.OPEN) return 0;
    const frame = seal(this.#key, header, body);
    // Parts are sized so this never happens; guards against the server silently dropping it.
    if (frame.length > MAX_FRAME_CHARS) throw new RangeError("frame too large");
    const addressed = `${to}:${frame}`;
    this.#ws.send(addressed);
    return addressed.length;
  }

  #handleServerEvent(raw) {
    let event;
    try {
      event = JSON.parse(raw);
    } catch {
      return;
    }
    // The server speaks only to clients it did not refuse. Refused ones wait
    // longer each time, because every attempt counts against their address.
    this.#retryMs = RETRY_MIN_MS;
    if (event.type === "peers") {
      const devices = Array.isArray(event.devices) ? event.devices : [];
      this.#retireOldRoom();
      // A host that vanished after its offer has moved or will come back moved.
      if (this.#successor && !devices.includes(this.#successor.host)) this.#follow();
      else this.#setPeers(devices);
    }
    if (event.type === "knocking") {
      this.#blocked = "knocking";
      this.#emitState(true);
    }
    if (event.type === "holdoff") {
      this.#outbox.holdOff(event.ms, event.per_hour);
      this.#emitForecast();
    }
    if (event.type === "knocks" && Array.isArray(event.devices)) this.#setKnocks(event.devices);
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
    if (header.t === "rekey") {
      this.#acceptSuccessor(from, header);
      return;
    }
    if (header.t === "rekeyed") {
      this.#confirmHandover(from, header.id);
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

  /** Phones reach only the host, so the offer can only come from it. */
  #acceptSuccessor(from, header) {
    const pairing = this.#host ? null : parsePairing(header.p);
    if (!pairing) return;
    this.#successor = { pairing, host: from };
    this.#emit("pairing", { pairing });
    this.#send({ t: "rekeyed", id: header.id }, undefined, from);
  }

  #confirmHandover(from, id) {
    const handover = this.#handover;
    if (!handover || handover.id !== id || !handover.waiting.delete(from)) return;
    handover.confirmed.push(from);
    if (handover.waiting.size === 0) handover.finish();
  }

  #follow() {
    const { pairing, host } = this.#successor;
    const old = this.#ws;
    this.#ws = null;
    old?.close();
    this.#adopt(pairing, [host]);
  }

  /** The caller has already let go of the old socket. */
  #adopt(pairing, expected) {
    this.#pairing = pairing;
    this.#key = keyBytesOf(pairing);
    this.#proof = pairingProofOf(pairing);
    this.#successor = null;
    this.#blocked = null;
    clearTimeout(this.#retryTimer);
    clearTimeout(this.#awaited?.timer);
    this.#awaited =
      expected.length > 0 ? { devices: expected, listed: [], timer: setTimeout(() => this.#stopAwaiting(), REJOIN_GRACE_MS) } : null;
    this.connect();
  }

  #stopAwaiting() {
    const { listed } = this.#awaited;
    this.#awaited = null;
    this.#setPeers(listed);
  }

  /**
   * Ending the old room tells its remaining phones to move along, or to
   * forget the pairing if they never got the new one.
   */
  #retireOldRoom() {
    const old = this.#retiring;
    if (!old) return;
    this.#retiring = null;
    if (old.readyState === WebSocket.OPEN) old.send(JSON.stringify({ type: "end" }));
    old.close();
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
    if (this.#awaited) {
      if (!this.#awaited.devices.every((device) => listed.includes(device))) {
        this.#awaited.listed = listed;
        return;
      }
      clearTimeout(this.#awaited.timer);
      this.#awaited = null;
    }
    // The server forgets removals when the room was empty in between, so a
    // removed device that slipped back in is removed again.
    const devices = listed.filter((device) => !this.#removed.has(device));
    for (const device of listed) if (this.#removed.has(device)) this.#sendControl({ type: "remove", device });
    this.#reachable = devices;
    this.#emit("peers", { count: devices.length, devices });
    this.#outbox.setDevices(devices);
  }

  /** A device the host turned down earlier is turned down again. */
  #setKnocks(listed) {
    for (const device of listed) if (this.#removed.has(device)) this.#sendControl({ type: "remove", device });
    this.#emit("knocks", { devices: listed.filter((device) => !this.#removed.has(device)) });
  }

  #lost() {
    this.#emitState(false);
    this.#setPeers([]);
    if (this.#host) this.#emit("knocks", { devices: [] });
  }

  #scheduleReconnect() {
    if (this.#closed) return;
    clearTimeout(this.#retryTimer);
    this.#retryTimer = setTimeout(() => this.connect(), this.#retryMs);
    this.#retryMs = Math.min(this.#retryMs * 2, RETRY_MAX_MS);
  }

  #reconnectNow(force) {
    if (this.#closed) return;
    // The old room may be gone by now; the new one is where the host is.
    if (this.#successor && (force || !this.#ws)) {
      this.#follow();
      return;
    }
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
