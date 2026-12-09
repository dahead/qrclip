// PC page: creates the pairing, shows it as a QR code and exchanges texts and files.

import { Channel } from "./channel.js";
import { deviceIdFrom, formatPairing, newPairing, parsePairing } from "./crypto.js";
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
  return { public_url: null, lan: [], version: null };
}

/** Addresses under which the phone can reach the server, preferred first. */
function candidateAddresses(info) {
  const only = (url) => [{ url, label: url }];
  if (info.public_url) return only(info.public_url);
  if (!LOOPBACK_HOSTS.has(location.hostname)) return only(location.origin);
  if (info.lan.length === 0) return only(location.origin);
  return info.lan.map(({ url, interface: name }) => ({ url, label: name ? `${name} – ${url}` : url }));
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

function loadCapacity() {
  const stored = Number(sessionStorage.getItem(CAPACITY_KEY));
  return Number.isInteger(stored) && stored >= DEFAULT_CAPACITY && stored <= MAX_CAPACITY ? stored : DEFAULT_CAPACITY;
}

/**
 * The QR code disappears once all expected phones are there, since the big
 * code only gets in the way then. After that only the user brings it back,
 * even if a phone briefly loses its connection.
 */
function setupQrToggle(channel, capacity) {
  const box = $("pairing");
  const toggle = $("toggle-qr");
  const setVisible = (visible) => {
    box.hidden = !visible;
    toggle.textContent = visible ? t("hideQr") : t("showQr");
  };
  toggle.addEventListener("click", () => setVisible(box.hidden));
  channel.addEventListener("peers", ({ detail }) => {
    if (detail.count === 0) setVisible(true);
    else if (detail.count >= capacity() - 1) setVisible(false);
  });
  return { show: () => setVisible(true) };
}

/**
 * "+ Add device" admits one more phone and shows the (unchanged) QR code.
 * Without this click the pairing stays strictly 1:1, so nobody can sneak in
 * with a photographed code.
 */
function setupAddDevice(channel, state, qr) {
  const button = $("add-device");
  const render = () => (button.hidden = state.capacity >= MAX_CAPACITY);
  button.addEventListener("click", () => {
    if (state.capacity >= MAX_CAPACITY) return;
    state.capacity++;
    sessionStorage.setItem(CAPACITY_KEY, String(state.capacity));
    channel.setCapacity(state.capacity);
    render();
    qr.show();
  });
  render();
}

/** Numbers phones in the order they show up. */
function phoneNames(channel) {
  const numbers = new Map();
  channel.addEventListener("peers", ({ detail }) => {
    for (const device of detail.devices) if (!numbers.has(device)) numbers.set(device, numbers.size + 1);
  });
  // With a single phone a name is pointless.
  return (device) => (numbers.size > 1 && numbers.has(device) ? t("phoneN", { n: numbers.get(device) }) : null);
}

async function main() {
  await initI18n();
  const pairing = loadOrCreatePairing();
  const state = { capacity: loadCapacity() };
  const channel = new Channel(pairing, deviceIdFrom(sessionStorage, DEVICE_KEY), { host: true, capacity: state.capacity });
  const senderName = phoneNames(channel);

  attachPairedVisibility(channel);
  attachStatus(channel, $("status"), t("peerPhone"));
  const { addFiles } = attachConversation(
    channel,
    { input: $("input"), attachments: $("attachments"), sendButton: $("send"), fileButton: $("file"), fileInput: $("file-input"), history: $("history"), error: $("error") },
    { autoCopy: true, peerName: t("peerPhone"), senderName },
  );
  // Focus the text field, so Ctrl+Enter sends what was just dropped or pasted.
  attachFileDropAndPaste((files) => {
    addFiles(files);
    $("input").focus();
  });
  const qr = setupQrToggle(channel, () => state.capacity);
  setupAddDevice(channel, state, qr);
  $("new-pairing").addEventListener("click", () => {
    sessionStorage.removeItem(STORAGE_KEY);
    sessionStorage.removeItem(CAPACITY_KEY);
    location.reload();
  });

  const info = await fetchServerInfo();
  setupAddressChoice(candidateAddresses(info), pairing);
  showVersion(info.version);
  channel.connect();
}

main();
