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

function setupQrToggle(channel) {
  const box = $("pairing");
  const toggle = $("toggle-qr");
  const setVisible = (visible) => {
    box.hidden = !visible;
    toggle.textContent = visible ? t("hideQr") : t("showQr");
  };
  toggle.addEventListener("click", () => setVisible(box.hidden));
  // Nach erfolgreicher Kopplung stoert der grosse Code nur.
  channel.addEventListener("peers", ({ detail }) => setVisible(detail.count === 0));
}

async function main() {
  await initI18n();
  const pairing = loadOrCreatePairing();
  const channel = new Channel(pairing, deviceIdFrom(sessionStorage, DEVICE_KEY));

  attachPairedVisibility(channel);
  attachStatus(channel, $("status"), t("peerPhone"));
  const { sendFiles } = attachConversation(
    channel,
    { input: $("input"), sendButton: $("send"), fileButton: $("file"), fileInput: $("file-input"), history: $("history"), error: $("error") },
    { autoCopy: true, peerName: t("peerPhone") },
  );
  attachFileDropAndPaste(sendFiles);
  setupQrToggle(channel);
  $("new-pairing").addEventListener("click", () => {
    sessionStorage.removeItem(STORAGE_KEY);
    location.reload();
  });

  const info = await fetchServerInfo();
  setupAddressChoice(candidateAddresses(info), pairing);
  showVersion(info.version);
  channel.connect();
}

main();
