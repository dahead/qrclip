// PC page: creates the pairing, shows it as a QR code and exchanges texts and files.

import { Channel } from "./channel.js";
import { confirmInPlace } from "./confirm.js";
import { deviceIdFrom, formatPairing, newPairing, parsePairing } from "./crypto.js";
import { el } from "./history.js";
import { initI18n, t } from "./i18n.js";
import { attachConversation, attachFileDropAndPaste, attachPairedVisibility, attachStatus } from "./ui.js";

// sessionStorage: the pairing survives a reload but goes away with the tab,
// so no key is left behind on shared PCs.
const STORAGE_KEY = "qrclip.pairing";
const DEVICE_KEY = "qrclip.device";
// localStorage: the network choice is no secret and should outlive the tab,
// so on a PC with a VPN it only has to be corrected once.
const ADDRESS_KEY = "qrclip.address";
// Group size including the PC; belongs to the pairing, hence sessionStorage like it.
const CAPACITY_KEY = "qrclip.capacity";
// Devices removed from this pairing; the server forgets them when the room is
// empty in between, so the PC keeps the list for as long as the pairing lives.
const REMOVED_KEY = "qrclip.removed";
const DEFAULT_CAPACITY = 2;
const MAX_CAPACITY = 8;
const LOOPBACK_HOSTS = new Set(["localhost", "127.0.0.1", "[::1]"]);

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

function setupAddressChoice(addresses, pairing) {
  const select = $("address");
  const show = (base) => renderQr(`${base}/s#${formatPairing(pairing)}`);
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
    toggle.textContent = visible ? t("hideQr") : t("showQr");
  };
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
    button.textContent = open > 0 ? t("addDeviceWaiting", { n: open }) : t("addDevice");
    button.title = open > 0 ? t("addDeviceWaitingHint") : "";
    button.hidden = open === 0 && !size.canGrow;
  };
  size.onChange = render;
  roster.onChange = render;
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
 * The phones of this pairing, numbered in the order they show up. A phone
 * that is away stays listed, because messages keep waiting for it until it
 * returns or is removed.
 */
class Roster {
  #list;
  #onRemove;
  #numbers = new Map();
  #next = 1;
  #connected = new Set();
  onChange = () => {};

  /** onRemove(device) runs once the user is sure about removing a phone. */
  constructor(channel, list, onRemove) {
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
      const button = el("button", "secondary", t("removeDevice"));
      button.type = "button";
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
    this.onChange();
  }
}

async function main() {
  await initI18n();
  const pairing = loadOrCreatePairing();
  const size = new GroupSize();
  const removed = loadRemoved();
  const channel = new Channel(pairing, deviceIdFrom(sessionStorage, DEVICE_KEY), { host: true, capacity: size.value, removed });
  const roster = new Roster(channel, $("devices"), (device) => {
    removed.push(device);
    sessionStorage.setItem(REMOVED_KEY, JSON.stringify(removed));
    channel.removeDevice(device);
    size.shrink(channel);
  });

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
  confirmInPlace($("new-pairing"), () => t("newPairingConfirm"), endPairing);

  const info = await fetchServerInfo();
  setupAddressChoice(candidateAddresses(info), pairing);
  showVersion(info.version);
  channel.connect();
}

main();
