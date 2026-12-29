// Transfer in parts: the outbox limits unacknowledged parts (otherwise the
// server's queue for the receiver overflows and drops messages), the inbox
// reassembles them.

import { MAX_BYTES, MAX_PARTS, concatBytes, fileMeta, groupSlot } from "./codec.js";

/** Unacknowledged parts at a time; small enough for the server's queue. */
const WINDOW = 4;
/** How long to wait without progress before resending. */
const RESEND_MS = 20000;
/** Partly received messages at a time; the oldest is dropped. */
const MAX_INCOMPLETE = 4;
const SEEN_LIMIT = 200;
const MS_PER_HOUR = 3600000;
/** Nonce, authenticator and header that a sealed part carries besides its body; rough, for estimates. */
const SEAL_OVERHEAD_BYTES = 160;

/** About the size of the base64 frame a part travels in. */
const frameChars = (part) => Math.ceil((part.length + SEAL_OVERHEAD_BYTES) / 3) * 4;

/**
 * The pace a server grants a sender whose network used up its data budget:
 * every frame sent has to be paid for by the refill before the next one is
 * relayed.
 */
class RefillPace {
  #bytesPerHour;

  constructor(bytesPerHour) {
    this.#bytesPerHour = bytesPerHour;
  }

  /** How long the refill takes to pay for a frame of this size. */
  msToPayFor(bytes) {
    return Math.ceil((bytes * MS_PER_HOUR) / this.#bytesPerHour);
  }
}

/**
 * Keeps own messages until every target device reported them complete
 * ("done"). Acked parts only drive the send window, which is per device
 * (the server buffers per device): a receiver that reloads in between lacks
 * acked parts, and without "done" it gets the whole message again. Targets are
 * all devices seen in this session: a phone whose screen is locked right now
 * gets the message once it is back with the same device ID, as long as the
 * sender's page stays open.
 */
export class Outbox {
  #queue = [];
  #devices = [];
  #members = new Set();
  #send;
  #busy;
  #timer = null;
  // While the server limits this sender: nothing goes out before #heldUntil,
  // and every part sent moves that time on by what it costs at #pace.
  #heldUntil = 0;
  #pace = null;

  /**
   * send(device, header, body) sends one part to one device and returns the
   * size of the frame the server counts, or 0 while there is no connection;
   * busy() tells whether data is still waiting in the socket buffer.
   */
  constructor(send, busy) {
    this.#send = send;
    this.#busy = busy;
  }

  /**
   * file = { name, type } for files, otherwise null; group = { id, i, n } is
   * the message's place among those sent together. Both travel in the first
   * part's header.
   */
  add(id, z, parts, { file = null, group = null } = {}) {
    const msg = { id, z, parts, file, group, targets: null };
    this.#assignTargets(msg);
    this.#queue.push(msg);
    this.pump();
  }

  /** Unacked parts go out again, since a returning device may have lost some. */
  setDevices(devices) {
    this.#devices = devices;
    for (const device of devices) this.#members.add(device);
    for (const msg of this.#queue) {
      this.#assignTargets(msg);
      for (const device of devices) msg.targets?.get(device)?.sent.clear();
    }
    this.pump();
  }

  /**
   * Stops waiting for a device that left the pairing for good. Returns the
   * new delivery state { id, delivered, total } of every message that was
   * still meant for it. A message left without any target waits for the next
   * device, like one queued before anyone was there.
   */
  forget(device) {
    this.#members.delete(device);
    this.#devices = this.#devices.filter((d) => d !== device);
    const changed = [];
    for (const msg of [...this.#queue]) {
      if (!msg.targets?.delete(device)) continue;
      if (msg.targets.size === 0) {
        msg.targets = null;
        this.#assignTargets(msg);
        continue;
      }
      changed.push(this.#delivery(msg));
    }
    this.pump();
    return changed;
  }

  /** Drops a message that is not delivered yet; parts already sent stay incomplete at the receiver. */
  cancel(id) {
    const at = this.#queue.findIndex((m) => m.id === id);
    if (at >= 0) this.#queue.splice(at, 1);
    this.pump();
  }

  /** Returns the progress, or null. */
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
   * Returns { id, delivered, total }, or null if this was already known;
   * delivered === total means finished.
   */
  done(id, from) {
    const msg = this.#find(id);
    const target = msg?.targets?.get(from);
    if (!target || target.done) return null;
    target.done = true;
    const delivery = this.#delivery(msg);
    this.pump();
    return delivery;
  }

  /**
   * The server drops this sender's frames for the next `ms` milliseconds,
   * because its network used up its data budget, which refills at
   * `bytesPerHour`. Sending stops until then and goes on part by part at
   * that pace, so nothing is uploaded only to be dropped. Parts on their way
   * count as lost; those that did arrive are acked during the wait.
   */
  holdOff(ms, bytesPerHour) {
    if (!(ms >= 0) || !(bytesPerHour > 0)) return;
    this.#heldUntil = Date.now() + ms;
    this.#pace = new RefillPace(bytesPerHour);
    for (const msg of this.#queue) {
      for (const target of msg.targets?.values() ?? []) target.sent.clear();
    }
    this.pump();
  }

  /**
   * While the server limits this sender: when each waiting message will
   * about have reached the devices that are there, as [{ id, at }] with `at`
   * in ms since the epoch, in the order the parts go out. Empty otherwise.
   */
  forecast() {
    if (!this.#pace) return [];
    // Parts already sent are paid for by then.
    let at = Math.max(this.#heldUntil, Date.now());
    const arrivals = new Map();
    for (const device of this.#devices) {
      for (const msg of this.#queue) {
        const target = msg.targets?.get(device);
        if (!target || target.done) continue;
        msg.parts.forEach((part, i) => {
          if (!target.sent.has(i) && !target.acked.has(i)) at += this.#pace.msToPayFor(frameChars(part));
        });
        arrivals.set(msg.id, at);
      }
    }
    return [...arrivals].map(([id, arrival]) => ({ id, at: arrival }));
  }

  /** Also takes the message out of the queue once every target has it. */
  #delivery(msg) {
    const total = msg.targets.size;
    const delivered = [...msg.targets.values()].filter((t) => t.done).length;
    if (delivered === total) this.#queue.splice(this.#queue.indexOf(msg), 1);
    return { id: msg.id, delivered, total };
  }

  pump() {
    // The budget refills while nothing is sent, so the next message tries
    // at full speed again.
    if (this.#queue.length === 0) this.#pace = null;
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
          if (i === 0 && msg.group) header.g = msg.group;
          if (Date.now() < this.#heldUntil) {
            this.#arm(true);
            return;
          }
          const sent = this.#send(device, header, msg.parts[i]);
          if (sent === 0) {
            this.#arm(false);
            return;
          }
          target.sent.add(i);
          inFlight++;
          if (this.#pace) this.#heldUntil = Date.now() + this.#pace.msToPayFor(sent);
        }
      }
    }
    this.#arm(this.#queue.length > 0);
  }

  /** Targets are fixed once there are members; until then the message waits. */
  #assignTargets(msg) {
    if (msg.targets || this.#members.size === 0) return;
    msg.targets = new Map([...this.#members].map((d) => [d, { sent: new Set(), acked: new Set(), done: false }]));
  }

  #find(id) {
    return this.#queue.find((m) => m.id === id);
  }

  /**
   * Restarted on every progress, which postpones the resend. While the
   * server holds this sender off, it wakes the outbox when that ends instead.
   */
  #arm(active) {
    clearTimeout(this.#timer);
    this.#timer = null;
    if (!active) return;
    const held = this.#heldUntil - Date.now();
    this.#timer = held > 0 ? setTimeout(() => this.pump(), held) : setTimeout(() => this.#onTimeout(), RESEND_MS);
  }

  #onTimeout() {
    // Slow line: data is still in flight, no reason to resend.
    if (this.#busy()) {
      this.#arm(true);
      return;
    }
    for (const msg of this.#queue) {
      for (const target of msg.targets?.values() ?? []) {
        if (target.done) continue;
        // All acked but never reported complete: the receiver lost parts (e.g. reloaded).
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
   * Returns { done: true, message } for the last missing part, { done: true }
   * for messages already complete (the sender missed the "done"), otherwise
   * { done: false }. message.file is { name, type } for files, otherwise null;
   * message.group is { id, index, size }.
   */
  accept(header, body) {
    const { id, i, n, z } = header;
    const partial = { done: false };
    if (!Number.isInteger(n) || n < 1 || n > MAX_PARTS) return partial;
    if (!Number.isInteger(i) || i < 0 || i >= n || typeof z !== "boolean") return partial;
    // Guards against replayed or duplicated messages.
    if (this.#seen.has(id)) return { done: true };

    let entry = this.#incomplete.get(id);
    if (!entry) {
      if (this.#incomplete.size >= MAX_INCOMPLETE) {
        this.#incomplete.delete(this.#incomplete.keys().next().value);
      }
      entry = { n, z, parts: new Array(n), have: 0, size: 0, file: null, group: null };
      this.#incomplete.set(id, entry);
    }
    if (entry.n !== n || entry.z !== z || entry.parts[i]) return partial;
    entry.parts[i] = body.slice();
    if (i === 0) {
      entry.file = fileMeta(header.f);
      entry.group = groupSlot(header.g, id);
    }
    entry.have++;
    entry.size += body.length;
    if (entry.size > MAX_BYTES) {
      this.#incomplete.delete(id);
      return partial;
    }
    if (entry.have < n) return partial;

    this.#incomplete.delete(id);
    this.#remember(id);
    return { done: true, message: { id, z, file: entry.file, group: entry.group, bytes: concatBytes(entry.parts) } };
  }

  #remember(id) {
    this.#seen.add(id);
    if (this.#seen.size > SEEN_LIMIT) this.#seen.delete(this.#seen.values().next().value);
  }
}
