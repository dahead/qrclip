// PC-Seite: erzeugt die Kopplung, zeigt sie als QR-Code und tauscht Texte und Dateien aus.

import { Channel } from "./channel.js";
import { deviceIdFrom, formatPairing, newPairing, parsePairing } from "./crypto.js";
import { initI18n, t } from "./i18n.js";
import { attachConversation, attachFileDropAndPaste, attachPairedVisibility, attachStatus } from "./ui.js";

// sessionStorage: Kopplung ueberlebt ein Neuladen, verschwindet aber mit dem Tab,
// damit auf geteilten PCs kein Schluessel liegen bleibt.
const STORAGE_KEY = "qrclip.pairing";
const DEVICE_KEY = "qrclip.device";
// localStorage: die Netzwerkwahl ist kein Geheimnis und soll den Tab ueberdauern,
// damit man sie auf einem PC mit VPN nur einmal korrigieren muss.
const ADDRESS_KEY = "qrclip.address";
// Gruppengroesse einschliesslich PC; gehoert zur Kopplung, daher wie sie im sessionStorage.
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
    // Ohne Info wird die aktuelle Adresse verwendet.
  }
  return { public_url: null, lan: [], version: null };
}

/** Adressen, unter denen das Smartphone den Server erreichen kann (bevorzugte zuerst). */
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
  // SVG-Ausgabe der Bibliothek; enthaelt nur Pfaddaten, keine Fremdeingaben.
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
 * QR-Code ein- und ausblenden. Er verschwindet, sobald alle erwarteten
 * Smartphones da sind, denn dann stoert der grosse Code nur. Danach blendet
 * ihn nur noch der Nutzer selbst wieder ein, auch wenn ein Smartphone kurz
 * die Verbindung verliert.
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
 * "+ Geraet hinzufuegen": erlaubt ein weiteres Smartphone und zeigt den
 * (unveraenderten) QR-Code. Ohne diesen Klick bleibt die Kopplung strikt 1:1,
 * damit niemand mit einem abfotografierten Code unbemerkt dazukommt.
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

/** Nummeriert Smartphones in der Reihenfolge, in der sie auftauchen. */
function phoneNames(channel) {
  const numbers = new Map();
  channel.addEventListener("peers", ({ detail }) => {
    for (const device of detail.devices) if (!numbers.has(device)) numbers.set(device, numbers.size + 1);
  });
  // Bei nur einem Smartphone ist ein Name ueberfluessig.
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
  const { sendFiles } = attachConversation(
    channel,
    { input: $("input"), sendButton: $("send"), fileButton: $("file"), fileInput: $("file-input"), history: $("history"), error: $("error") },
    { autoCopy: true, peerName: t("peerPhone"), senderName },
  );
  attachFileDropAndPaste(sendFiles);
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
