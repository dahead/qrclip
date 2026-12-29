// PC page: creates the pairing, shows it as a QR code and exchanges texts and files.

import { Channel } from "./channel.js";
import { confirmInPlace } from "./confirm.js";
import { deviceIdFrom, formatPairing, hostSecretFrom, newPairing, parsePairing } from "./crypto.js";
import { QR_ICON_PATH, UNLINK_PATH, el, showIcons, showText } from "./history.js";
import { initI18n, t } from "./i18n.js";
import { attachConversation, attachFileDropAndPaste, attachPairedVisibility, attachStatus } from "./ui.js";

// sessionStorage: the pairing survives a reload but goes away with the tab,
// so no key is left behind on shared PCs.
const STORAGE_KEY = "qrclip.pairing";
const DEVICE_KEY = "qrclip.device";
// sessionStorage like the pairing: a reloaded tab stays the host of its rooms.
const HOST_SECRET_KEY = "qrclip.hostSecret";
// localStorage: the network choice is no secret and should outlive the tab,
// so on a PC with a VPN it only has to be corrected once.
const ADDRESS_KEY = "qrclip.address";
// Group size including the PC; belongs to the pairing, hence sessionStorage like it.
const CAPACITY_KEY = "qrclip.capacity";
// Devices removed from this pairing; the server forgets them when the room is
// empty in between, so the PC keeps the list for as long as the pairing lives.
const REMOVED_KEY = "qrclip.removed";
// localStorage: whether others may ask to join is a habit of this PC's user,
// not a property of one pairing.
const KNOCK_KEY = "qrclip.knock";
const DEFAULT_CAPACITY = 2;
const MAX_CAPACITY = 8;
/** How long the button confirms a renewed key before it can be used again. */
const RENEWED_NOTE_MS = 1500;
const LOOPBACK_HOSTS = new Set(["localhost", "127.0.0.1", "[::1]"]);

/** A phone with a plus next to it. */
const ADD_PHONE_PATH = "M5 3h8a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM8 18h2M19 9v6M16 12h6";
const KEY_PATH = "M2 15.5a5.5 5.5 0 1 0 11 0 5.5 5.5 0 1 0-11 0M21 2l-9.6 9.6M15.5 7.5l3 3L22 7l-3-3";
const REFRESH_PATH = "M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8M21 3v5h-5M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16M8 16H3v5";

const $ = (id) => document.getElementById(id);

function loadOrCreatePairing() {
  const stored = parsePairing(sessionStorage.getItem(STORAGE_KEY));
  if (stored) return stored;
  const pairing = newPairing();
  sessionStorage.setItem(STORAGE_KEY, formatPairing(pairing));
  return pairing;
}

async function fetchServerInfo() {
  try {
    const response = await fetch("/api/info", { cache: "no-store" });
    if (response.ok) return await response.json();
  } catch {
    // Without info the current address is used.
  }
  return { public_url: null, lan: [], local_url: null, version: null };
}

/**
 * Addresses under which the phone can reach the server, preferred first. The
 * mDNS name comes last: it survives a change of the PC's IP address, but some
 * phones and Wi-Fi networks cannot resolve it, so it is never the default.
 */
function candidateAddresses(info) {
  const only = (url) => [{ url, label: url }];
  if (info.public_url) return only(info.public_url);
  const direct =
    !LOOPBACK_HOSTS.has(location.hostname) || info.lan.length === 0
      ? only(location.origin)
      : info.lan.map(({ url, interface: name }) => ({ url, label: name ? `${name} – ${url}` : url }));
  const named = info.local_url && !direct.some(({ url }) => url === info.local_url);
  return named ? [...direct, { url: info.local_url, label: t("addressLocalName", { url: info.local_url }) }] : direct;
}

function renderQr(url) {
  const qr = window.qrcode(0, "M");
  qr.addData(url);
  qr.make();
  // The library's SVG holds only path data, no foreign input.
  $("qr").innerHTML = qr.createSvgTag({ cellSize: 6, margin: 4, scalable: true });
  $("pair-link").textContent = url;
}

/** Returns { show(pairing) } for putting another pairing into the code. */
function setupAddressChoice(addresses, pairing) {
  const select = $("address");
  let current = pairing;
  const show = (base) => renderQr(`${base}/s#${formatPairing(current)}`);
  select.replaceChildren(...addresses.map(({ url, label }) => new Option(label, url)));
  select.hidden = addresses.length < 2;
  $("address-hint").hidden = addresses.length < 2;

  const remembered = localStorage.getItem(ADDRESS_KEY);
  if (addresses.some(({ url }) => url === remembered)) select.value = remembered;
  select.addEventListener("change", () => {
    localStorage.setItem(ADDRESS_KEY, select.value);
    show(select.value);
  });
  show(select.value);
  return {
    show: (next) => {
      current = next;
      show(select.value);
    },
  };
}

function showVersion(version) {
  if (!version) return;
  $("version").textContent = `qrclip ${version}`;
  $("version").hidden = false;
}

/** How many devices may join the pairing, the PC included. */
class GroupSize {
  #value;
  onChange = () => {};

  constructor() {
    const stored = Number(sessionStorage.getItem(CAPACITY_KEY));
    this.#value = Number.isInteger(stored) && stored >= DEFAULT_CAPACITY && stored <= MAX_CAPACITY ? stored : DEFAULT_CAPACITY;
  }

  get value() {
    return this.#value;
  }

  get canGrow() {
    return this.#value < MAX_CAPACITY;
  }

  grow(channel) {
    this.#set(channel, this.#value + 1);
  }

  /**
   * Seats nobody has taken yet. The very first seat does not count: without
   * it there would be no pairing at all, so it cannot be closed either.
   */
  openSeats(phones) {
    return Math.max(0, this.#value - Math.max(DEFAULT_CAPACITY, phones + 1));
  }

  closeOpenSeats(channel, phones) {
    this.#set(channel, phones + 1);
  }

  /** A removed device gives its seat back, so nobody takes it unnoticed. */
  shrink(channel) {
    this.#set(channel, this.#value - 1);
  }

  #set(channel, value) {
    const clamped = Math.min(MAX_CAPACITY, Math.max(DEFAULT_CAPACITY, value));
    if (clamped === this.#value) return;
    this.#value = clamped;
    sessionStorage.setItem(CAPACITY_KEY, String(clamped));
    channel.setCapacity(clamped);
    this.onChange();
  }
}

function loadRemoved() {
  try {
    const list = JSON.parse(sessionStorage.getItem(REMOVED_KEY));
    return Array.isArray(list) ? list.filter((device) => typeof device === "string") : [];
  } catch {
    return [];
  }
}

/**
 * The QR code disappears once all expected phones are there, since the big
 * code only gets in the way then. After that only the user brings it back,
 * even if a phone briefly loses its connection.
 */
function setupQrToggle(channel, size) {
  const box = $("pairing");
  const toggle = $("toggle-qr");
  const setVisible = (visible) => {
    box.hidden = !visible;
    showIcons(toggle, [QR_ICON_PATH], visible ? t("hideQr") : t("showQr"));
    toggle.setAttribute("aria-pressed", String(visible));
  };
  setVisible(!box.hidden);
  toggle.addEventListener("click", () => setVisible(box.hidden));
  channel.addEventListener("peers", ({ detail }) => {
    if (detail.count === 0) setVisible(true);
    else if (detail.count >= size.value - 1) setVisible(false);
  });
  return { show: () => setVisible(true), hide: () => setVisible(false) };
}

/**
 * One button with two states. Idle, it admits one more phone and shows the
 * (unchanged) QR code; without this click the pairing stays closed, so nobody
 * can sneak in with a photographed code. While a seat is open it says so and
 * a click closes the seat again, so an open seat is never left behind unseen.
 */
function setupAddDevice(channel, size, roster, qr) {
  const button = $("add-device");
  const render = () => {
    const open = size.openSeats(roster.count);
    button.classList.toggle("waiting", open > 0);
    if (open > 0) showText(button, t("addDeviceWaiting", { n: open }), t("addDeviceWaitingHint"));
    else showIcons(button, [ADD_PHONE_PATH], t("addDevice"));
    button.hidden = open === 0 && !size.canGrow;
  };
  size.onChange = render;
  roster.addEventListener("change", render);
  button.addEventListener("click", () => {
    if (size.openSeats(roster.count) > 0) {
      size.closeOpenSeats(channel, roster.count);
      qr.hide();
    } else if (size.canGrow) {
      size.grow(channel);
      qr.show();
    }
  });
  render();
}

/**
 * With the switch on, a phone that scans the code of a full pairing is not
 * turned away but listed here until the user allows or denies it. Allowing
 * adds exactly one seat, which the server gives to that phone alone. Denying
 * locks the phone out of this pairing, otherwise it would ask again at once.
 */
function setupKnocking(channel, size, roster, lockOut) {
  const toggle = $("knock");
  const list = $("knocks");
  let waiting = [];
  const render = () => {
    const room = size.canGrow || size.openSeats(roster.count) > 0;
    const items = waiting.map((device) => {
      const state = el("span", "device-state", t("knockState"));
      state.dataset.kind = "wait";
      const allow = el("button", "", t("knockAllow"));
      allow.type = "button";
      allow.disabled = !room;
      allow.title = room ? "" : t("knockNoRoom", { max: MAX_CAPACITY });
      allow.addEventListener("click", () => {
        channel.admit(device);
        size.grow(channel);
      });
      const deny = el("button", "secondary", t("knockDeny"));
      deny.type = "button";
      deny.addEventListener("click", () => lockOut(device));
      const item = el("li", "device knock");
      item.append(el("span", "device-name", t("knockName")), state, allow, deny);
      return item;
    });
    list.replaceChildren(...items);
    list.hidden = items.length === 0;
  };
  toggle.checked = knockingEnabled();
  toggle.parentElement.title = t("knockSwitchHint");
  toggle.addEventListener("change", () => {
    if (toggle.checked) localStorage.setItem(KNOCK_KEY, "1");
    else localStorage.removeItem(KNOCK_KEY);
    channel.setKnocking(toggle.checked);
  });
  channel.addEventListener("knocks", ({ detail }) => {
    waiting = detail.devices;
    render();
  });
  roster.addEventListener("change", render);
}

function knockingEnabled() {
  return localStorage.getItem(KNOCK_KEY) === "1";
}

/**
 * The phones of this pairing, numbered in the order they show up. A phone
 * that is away stays listed, because messages keep waiting for it until it
 * returns or is removed. Fires "change" whenever the list was redrawn.
 */
class Roster extends EventTarget {
  #list;
  #onRemove;
  #numbers = new Map();
  #next = 1;
  #connected = new Set();

  /** onRemove(device) runs once the user is sure about removing a phone. */
  constructor(channel, list, onRemove) {
    super();
    this.#list = list;
    this.#onRemove = onRemove;
    channel.addEventListener("peers", ({ detail }) => {
      this.#connected = new Set(detail.devices);
      for (const device of detail.devices) if (!this.#numbers.has(device)) this.#numbers.set(device, this.#next++);
      this.#render();
    });
  }

  /** Phones that hold a seat, connected or away. */
  get count() {
    return this.#numbers.size;
  }

  /** Phones that hold a seat but are not reachable right now. */
  get awayCount() {
    return this.#numbers.size - this.#connected.size;
  }

  /**
   * Drops every phone not in devices without locking it out, and returns the
   * dropped ones. The kept phones keep their numbers.
   */
  retain(devices) {
    const dropped = [...this.#numbers.keys()].filter((device) => !devices.includes(device));
    for (const device of dropped) {
      this.#numbers.delete(device);
      this.#connected.delete(device);
    }
    this.#render();
    return dropped;
  }

  /** Sender name for the history; with a single phone a name is pointless. */
  nameOf(device) {
    return this.#numbers.size > 1 && this.#numbers.has(device) ? this.#label(device) : null;
  }

  #label(device) {
    return t("phoneN", { n: this.#numbers.get(device) });
  }

  #remove(device) {
    this.#numbers.delete(device);
    this.#connected.delete(device);
    this.#onRemove(device);
    this.#render();
  }

  #render() {
    const items = [...this.#numbers.keys()].map((device) => {
      const connected = this.#connected.has(device);
      const state = el("span", "device-state", connected ? t("deviceConnected") : t("deviceAway"));
      state.dataset.kind = connected ? "ok" : "wait";
      const button = el("button", "secondary device-remove", "×");
      button.type = "button";
      button.setAttribute("aria-label", t("removeDevice"));
      button.title = t("removeDeviceHint", { name: this.#label(device) });
      confirmInPlace(
        button,
        () => t("removeDeviceConfirm"),
        () => this.#remove(device),
      );
      const item = el("li", "device");
      item.append(el("span", "device-name", this.#label(device)), state, button);
      return item;
    });
    this.#list.replaceChildren(...items);
    this.#list.hidden = items.length === 0;
    this.dispatchEvent(new Event("change"));
  }
}

/**
 * Gives the pairing a new session ID and key while the connected phones
 * stay: they get the new pairing over the old, still encrypted channel and
 * follow without scanning. Everyone else holding the old code is out, be it
 * a phone that is away or a photo of the screen. History and waiting
 * messages stay on both sides.
 */
function setupRenewKey(channel, roster, size, code) {
  const button = $("renew-key");
  const idle = () => showIcons(button, [KEY_PATH, REFRESH_PATH], t("renewKey"), t("renewKeyHint"));
  idle();
  const renew = async () => {
    button.disabled = true;
    const next = newPairing();
    const { offered, confirmed } = await channel.handOver(next);
    // A phone that did not confirm in time keeps its seat: it follows as
    // soon as it wakes up. Phones that were away cannot follow at all.
    for (const device of roster.retain(offered)) channel.forgetDevice(device);
    size.closeOpenSeats(channel, roster.count);
    sessionStorage.setItem(STORAGE_KEY, formatPairing(next));
    code.show(next);
    channel.moveTo(next, confirmed);
    showText(button, t("renewKeyDone"));
    setTimeout(() => {
      idle();
      button.disabled = false;
    }, RENEWED_NOTE_MS);
  };
  // Icons alone do not say what a click does, so the button always asks first.
  confirmInPlace(button, () => (roster.awayCount > 0 ? t("renewKeyConfirm") : t("renewKeyAsk")), renew);
}

async function main() {
  await initI18n();
  const pairing = loadOrCreatePairing();
  const size = new GroupSize();
  const removed = loadRemoved();
  const channel = new Channel(pairing, deviceIdFrom(sessionStorage, DEVICE_KEY), {
    hostSecret: hostSecretFrom(sessionStorage, HOST_SECRET_KEY),
    capacity: size.value,
    knock: knockingEnabled(),
    removed,
  });
  const lockOut = (device) => {
    removed.push(device);
    sessionStorage.setItem(REMOVED_KEY, JSON.stringify(removed));
    channel.removeDevice(device);
  };
  const roster = new Roster(channel, $("devices"), (device) => {
    lockOut(device);
    size.shrink(channel);
  });
  setupKnocking(channel, size, roster, lockOut);

  attachPairedVisibility(channel);
  attachStatus(channel, $("status"), t("peerPhone"));
  const { addFiles } = attachConversation(
    channel,
    { input: $("input"), attachments: $("attachments"), sendButton: $("send"), fileButton: $("file"), fileInput: $("file-input"), history: $("history"), clearButton: $("clear-history"), error: $("error") },
    { autoCopy: true, peerName: t("peerPhone"), senderName: (device) => roster.nameOf(device) },
  );
  // Focus the text field, so Ctrl+Enter sends what was just dropped or pasted.
  attachFileDropAndPaste((files) => {
    addFiles(files);
    $("input").focus();
  });
  // The composer stays while a phone is merely away, since messages wait for
  // it; with no phone at all there is nobody a message could wait for.
  roster.addEventListener("change", () => ($("composer").hidden = roster.count === 0));
  const qr = setupQrToggle(channel, size);
  setupAddDevice(channel, size, roster, qr);
  const endPairing = async () => {
    // Connected phones are told to forget the old key before it is replaced.
    await channel.end();
    sessionStorage.removeItem(STORAGE_KEY);
    sessionStorage.removeItem(CAPACITY_KEY);
    sessionStorage.removeItem(REMOVED_KEY);
    location.reload();
  };
  showIcons($("new-pairing"), [UNLINK_PATH], t("newPairing"));
  confirmInPlace($("new-pairing"), () => t("newPairingConfirm"), endPairing);

  const info = await fetchServerInfo();
  const code = setupAddressChoice(candidateAddresses(info), pairing);
  setupRenewKey(channel, roster, size, code);
  showVersion(info.version);
  channel.connect();
}

main();
