// Phone page: takes the pairing from the scanned link and exchanges texts and files.

import { confirmInPlace } from "./confirm.js";
import { Channel } from "./channel.js";
import { deviceIdFrom, formatPairing, parsePairing } from "./crypto.js";
import { QR_ICON_PATH, UNLINK_PATH, el, icon, showIcons } from "./history.js";
import { initI18n, t } from "./i18n.js";
import { readQrCode } from "./scan.js";
import { attachConversation, attachFileDropAndPaste, attachPairedVisibility, attachStatus } from "./ui.js";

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
  const scanned = formatPairing(fromUrl);
  // The device ID belongs to the pairing: the PC refuses the ID of a phone it
  // removed, and scanning anew is how such a phone asks to be let in again.
  // Scanning the code it already holds keeps the ID, so it replaces its own
  // stale connection instead of taking a second seat.
  if (localStorage.getItem(STORAGE_KEY) !== scanned) localStorage.removeItem(DEVICE_KEY);
  localStorage.setItem(STORAGE_KEY, scanned);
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

/** Why a photo did not lead to a pairing. */
const ScanFailure = Object.freeze({
  noCode: { explain: () => t("scanNoCode") },
  foreignCode: { explain: () => t("scanForeignCode") },
});

/** The link a qrclip code holds, or null for any other content. */
function pairingLinkFrom(text) {
  let url;
  try {
    url = new URL(text);
  } catch {
    return null;
  }
  const web = url.protocol === "http:" || url.protocol === "https:";
  return web && url.pathname.endsWith("/s") && parsePairing(url.hash.slice(1)) ? url : null;
}

/** Ends up where the camera app would have led, but stays in this tab. */
function followPairingLink(url) {
  if (url.origin === location.origin && url.pathname === location.pathname) {
    // A changed fragment alone loads nothing, and the pairing is read on load.
    location.hash = url.hash;
    location.reload();
  } else {
    location.href = url.href;
  }
}

/**
 * A button that pairs from a photo of the PC's QR code, so nobody has to
 * leave the browser for the camera app. It shows its own progress; only a
 * failure needs the line below it.
 */
function setupScan(container, { primary }) {
  const label = el("span", "", t("scanCode"));
  const button = el("button", primary ? "with-icon" : "secondary with-icon");
  button.type = "button";
  button.append(icon(QR_ICON_PATH), label);
  const input = el("input");
  input.type = "file";
  input.accept = "image/*";
  // Opens the rear camera right away instead of the photo library.
  input.capture = "environment";
  input.hidden = true;
  const failure = el("p", "error");
  failure.setAttribute("role", "alert");

  const scan = async (file) => {
    let text;
    try {
      text = await readQrCode(file);
    } catch {
      return ScanFailure.noCode;
    }
    if (text === null) return ScanFailure.noCode;
    const link = pairingLinkFrom(text);
    if (!link) return ScanFailure.foreignCode;
    followPairingLink(link);
    return null;
  };

  button.addEventListener("click", () => input.click());
  input.addEventListener("change", async () => {
    const [file] = input.files;
    // Reset so the same photo can be picked again.
    input.value = "";
    if (!file) return;
    failure.textContent = "";
    button.disabled = true;
    label.textContent = t("scanReading");
    const failed = await scan(file);
    // On success the page is already on its way to the pairing.
    if (!failed) return;
    button.disabled = false;
    label.textContent = t("scanCode");
    failure.textContent = failed.explain();
  });
  container.append(button, input, failure);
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
  setupScan($("scan-unpaired"), { primary: true });
  setupScan($("scan-away"), { primary: false });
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
    // The PC is there and deciding; the hint about an absent PC would mislead.
    if (detail.blocked === "knocking") $("away").hidden = true;
  });
  channel.addEventListener("peers", ({ detail }) => {
    pcReachable = detail.count > 0;
    if (pcReachable) touchContact();
  });
  // The PC renewed the key; a reload must come back with the new pairing.
  channel.addEventListener("pairing", ({ detail }) => {
    localStorage.setItem(STORAGE_KEY, formatPairing(detail.pairing));
    touchContact();
  });
  contactTimer = setInterval(() => {
    if (pcReachable) touchContact();
    else if (contactExpired()) unpair(Unpaired.expired);
  }, CONTACT_CHECK_MS);

  attachPairedVisibility(channel);
  attachStatus(channel, $("status"), t("peerPc"));
  const { addFiles } = attachConversation(
    channel,
    // Without accept/capture the phone offers camera, gallery and files on its own.
    { input: $("input"), attachments: $("attachments"), sendButton: $("send"), fileButton: $("file"), fileInput: $("file-input"), history: $("history"), clearButton: $("clear-history"), error: $("error") },
    { autoCopy: false, peerName: t("peerPc") },
  );
  // The device that joined may be a computer as well.
  attachFileDropAndPaste((files) => {
    addFiles(files);
    $("input").focus();
  });
  setupPasteButton($("input"));
  showIcons($("unpair"), [UNLINK_PATH], t("unpair"));
  confirmInPlace(
    $("unpair"),
    () => t("unpairConfirm"),
    () => unpair(Unpaired.byUser),
  );

  $("paired").hidden = false;
  channel.connect();
}

main();
