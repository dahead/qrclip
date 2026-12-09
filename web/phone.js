// Phone page: takes the pairing from the scanned link and exchanges texts and files.

import { Channel } from "./channel.js";
import { deviceIdFrom, formatPairing, parsePairing } from "./crypto.js";
import { initI18n, t } from "./i18n.js";
import { attachConversation, attachPairedVisibility, attachStatus } from "./ui.js";

// localStorage: the pairing stays as long as the PC tab is open, so scanning
// is only needed the first time.
const STORAGE_KEY = "qrclip.pairing";
const DEVICE_KEY = "qrclip.device";

const $ = (id) => document.getElementById(id);

/** Also strips the fragment, so the key does not linger in the address bar. */
function takePairingFromUrl() {
  const fromUrl = parsePairing(location.hash.slice(1));
  if (!fromUrl) return null;
  localStorage.setItem(STORAGE_KEY, formatPairing(fromUrl));
  history.replaceState(null, "", location.pathname);
  return fromUrl;
}

function setupPasteButton(input) {
  const button = $("paste");
  // readText exists only in secure contexts (HTTPS).
  if (!(window.isSecureContext && navigator.clipboard?.readText)) return;
  button.hidden = false;
  button.addEventListener("click", async () => {
    try {
      input.value = await navigator.clipboard.readText();
      // Setting the value fires no event, and the field sizes itself on input.
      input.dispatchEvent(new Event("input"));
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
    // Without accept/capture the phone offers camera, gallery and files on its own.
    { input: $("input"), attachments: $("attachments"), sendButton: $("send"), fileButton: $("file"), fileInput: $("file-input"), history: $("history"), error: $("error") },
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
