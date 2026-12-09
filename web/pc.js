// PC-Seite: erzeugt die Kopplung, zeigt sie als QR-Code und tauscht Texte und Dateien aus.

import { Channel } from "./channel.js";
import { deviceIdFrom, formatPairing, newPairing, parsePairing } from "./crypto.js";
import { initI18n, t } from "./i18n.js";
import { attachConversation, attachFileDropAndPaste, attachPairedVisibility, attachStatus } from "./ui.js";

// sessionStorage: Kopplung ueberlebt ein Neuladen, verschwindet aber mit dem Tab,
// damit auf geteilten PCs kein Schluessel liegen bleibt.
const STORAGE_KEY = "qrclip.pairing";
const DEVICE_KEY = "qrclip.device";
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
  return { public_url: null, lan_urls: [] };
}

/** Adressen, unter denen das Smartphone den Server erreichen kann (bevorzugte zuerst). */
function candidateBaseUrls(info) {
  if (info.public_url) return [info.public_url];
  if (!LOOPBACK_HOSTS.has(location.hostname)) return [location.origin];
  return info.lan_urls.length > 0 ? info.lan_urls : [location.origin];
}

function renderQr(url) {
  const qr = window.qrcode(0, "M");
  qr.addData(url);
  qr.make();
  // SVG-Ausgabe der Bibliothek; enthaelt nur Pfaddaten, keine Fremdeingaben.
  $("qr").innerHTML = qr.createSvgTag({ cellSize: 6, margin: 4, scalable: true });
  $("pair-link").textContent = url;
}

function setupAddressChoice(baseUrls, pairing) {
  const select = $("address");
  const show = (base) => renderQr(`${base}/s#${formatPairing(pairing)}`);
  select.replaceChildren(...baseUrls.map((url) => new Option(url, url)));
  select.hidden = baseUrls.length < 2;
  $("address-hint").hidden = baseUrls.length < 2;
  select.addEventListener("change", () => show(select.value));
  show(baseUrls[0]);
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

  setupAddressChoice(candidateBaseUrls(await fetchServerInfo()), pairing);
  channel.connect();
}

main();
