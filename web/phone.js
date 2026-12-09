// Smartphone-Seite: uebernimmt die Kopplung aus dem gescannten Link und tauscht Texte und Dateien aus.

import { Channel } from "./channel.js";
import { deviceIdFrom, formatPairing, parsePairing } from "./crypto.js";
import { initI18n, t } from "./i18n.js";
import { attachConversation, attachPairedVisibility, attachStatus } from "./ui.js";

// localStorage: Kopplung bleibt erhalten, solange der PC-Tab offen ist,
// so muss nur beim ersten Mal gescannt werden.
const STORAGE_KEY = "qrclip.pairing";
const DEVICE_KEY = "qrclip.device";

const $ = (id) => document.getElementById(id);

/** Kopplung aus dem URL-Fragment uebernehmen und aus der Adresszeile entfernen. */
function takePairingFromUrl() {
  const fromUrl = parsePairing(location.hash.slice(1));
  if (!fromUrl) return null;
  localStorage.setItem(STORAGE_KEY, formatPairing(fromUrl));
  history.replaceState(null, "", location.pathname);
  return fromUrl;
}

function setupPasteButton(input) {
  const button = $("paste");
  // readText gibt es nur in sicheren Kontexten (HTTPS).
  if (!(window.isSecureContext && navigator.clipboard?.readText)) return;
  button.hidden = false;
  button.addEventListener("click", async () => {
    try {
      input.value = await navigator.clipboard.readText();
    } catch {
      input.focus();
    }
  });
}

function showUnpaired() {
  $("unpaired").hidden = false;
  $("paired").hidden = true;
}

async function main() {
  await initI18n();
  const pairing = takePairingFromUrl() ?? parsePairing(localStorage.getItem(STORAGE_KEY));
  if (!pairing) {
    showUnpaired();
    return;
  }

  const channel = new Channel(pairing, deviceIdFrom(localStorage, DEVICE_KEY));
  attachPairedVisibility(channel);
  attachStatus(channel, $("status"), t("peerPc"));
  attachConversation(
    channel,
    // Ohne accept/capture bietet das Smartphone selbst Kamera, Galerie und Dateien an.
    { input: $("input"), sendButton: $("send"), fileButton: $("file"), fileInput: $("file-input"), history: $("history"), error: $("error") },
    { autoCopy: false, peerName: t("peerPc") },
  );
  setupPasteButton($("input"));
  $("unpair").addEventListener("click", () => {
    channel.close();
    localStorage.removeItem(STORAGE_KEY);
    showUnpaired();
  });

  $("paired").hidden = false;
  channel.connect();
}

main();
