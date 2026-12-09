// Phone page: takes the pairing from the scanned link and exchanges texts and files.

import { Channel } from "./channel.js";
import { deviceIdFrom, formatPairing, parsePairing } from "./crypto.js";
import { initI18n, t } from "./i18n.js";
import { attachConversation, attachPairedVisibility, attachStatus } from "./ui.js";

// localStorage: the pairing stays as long as the PC tab is open, so scanning
// is only needed the first time.
const STORAGE_KEY = "qrclip.pairing";
const CONTACT_KEY = "qrclip.contact";
const DEVICE_KEY = "qrclip.device";
// A PC tab that was closed never tells the phone, so a key the PC has not
// answered for this long is deleted instead of staying on the phone forever.
const PAIRING_TTL_MS = 24 * 60 * 60 * 1000;
const CONTACT_CHECK_MS = 60 * 1000;

const $ = (id) => document.getElementById(id);

/** Why the phone holds no pairing; some reasons deserve an explanation. */
const Unpaired = Object.freeze({
  never: { explain: () => null },
  byUser: { explain: () => null },
  expired: { explain: () => t("unpairedExpired") },
  removed: { explain: () => t("unpairedRemoved") },
  ended: { explain: () => t("unpairedEnded") },
});

function touchContact() {
  localStorage.setItem(CONTACT_KEY, String(Date.now()));
}

function contactExpired() {
  const last = Number(localStorage.getItem(CONTACT_KEY));
  // A pairing stored before contact times existed starts counting now.
  if (!Number.isFinite(last) || last <= 0) {
    touchContact();
    return false;
  }
  return Date.now() - last > PAIRING_TTL_MS;
}

function forgetPairing() {
  localStorage.removeItem(STORAGE_KEY);
  localStorage.removeItem(CONTACT_KEY);
}

/** Also strips the fragment, so the key does not linger in the address bar. */
function takePairingFromUrl() {
  const fromUrl = parsePairing(location.hash.slice(1));
  if (!fromUrl) return null;
  localStorage.setItem(STORAGE_KEY, formatPairing(fromUrl));
  touchContact();
  history.replaceState(null, "", location.pathname);
  return fromUrl;
}

/** Returns { pairing } or { unpaired: reason }. */
function loadPairing() {
  const scanned = takePairingFromUrl();
  if (scanned) return { pairing: scanned };
  const pairing = parsePairing(localStorage.getItem(STORAGE_KEY));
  if (!pairing) return { unpaired: Unpaired.never };
  if (contactExpired()) {
    forgetPairing();
    return { unpaired: Unpaired.expired };
  }
  return { pairing };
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

function showUnpaired(reason) {
  const explanation = reason.explain();
  $("unpaired-reason").textContent = explanation ?? "";
  $("unpaired-reason").hidden = explanation === null;
  $("unpaired").hidden = false;
  $("paired").hidden = true;
}

async function main() {
  await initI18n();
  const { pairing, unpaired } = loadPairing();
  if (!pairing) {
    showUnpaired(unpaired);
    return;
  }

  const channel = new Channel(pairing, deviceIdFrom(localStorage, DEVICE_KEY));
  let pcReachable = false;
  let contactTimer = null;
  const unpair = (reason) => {
    clearInterval(contactTimer);
    channel.close();
    forgetPairing();
    showUnpaired(reason);
  };
  channel.addEventListener("state", ({ detail }) => {
    if (detail.blocked === "removed") unpair(Unpaired.removed);
    if (detail.blocked === "ended") unpair(Unpaired.ended);
  });
  channel.addEventListener("peers", ({ detail }) => {
    pcReachable = detail.count > 0;
    if (pcReachable) touchContact();
  });
  contactTimer = setInterval(() => {
    if (pcReachable) touchContact();
    else if (contactExpired()) unpair(Unpaired.expired);
  }, CONTACT_CHECK_MS);

  attachPairedVisibility(channel);
  attachStatus(channel, $("status"), t("peerPc"));
  attachConversation(
    channel,
    // Without accept/capture the phone offers camera, gallery and files on its own.
    { input: $("input"), attachments: $("attachments"), sendButton: $("send"), fileButton: $("file"), fileInput: $("file-input"), history: $("history"), clearButton: $("clear-history"), error: $("error") },
    { autoCopy: false, peerName: t("peerPc") },
  );
  setupPasteButton($("input"));
  $("unpair").addEventListener("click", () => unpair(Unpaired.byUser));

  $("paired").hidden = false;
  channel.connect();
}

main();
