// Gemeinsame Oberflaechen-Bausteine fuer PC- und Smartphone-Seite.

import { MAX_BYTES, TooLargeError, isPreviewable } from "./codec.js";
import { locale, t } from "./i18n.js";

// Sehr lange Texte nur angerissen anzeigen; das Rendern von Megabytes im
// Verlauf macht die Seite traege. Kopiert wird immer der ganze Text.
const PREVIEW_CHARS = 10000;
const MAX_MB = MAX_BYTES / (1024 * 1024);

/** Kopiert Text in die Zwischenablage; ohne HTTPS ueber den aelteren execCommand-Weg. */
export async function copyText(text) {
  if (window.isSecureContext && navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      // Faellt z. B. ohne Fokus oder Nutzeraktion aus; Fallback versuchen.
    }
  }
  const area = document.createElement("textarea");
  area.value = text;
  area.setAttribute("readonly", "");
  area.className = "offscreen";
  document.body.append(area);
  area.select();
  let ok = false;
  try {
    ok = document.execCommand("copy");
  } catch {
    ok = false;
  }
  area.remove();
  return ok;
}

export function setStatus(el, text, kind) {
  el.textContent = text;
  el.dataset.kind = kind;
}

function el(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

/** Eintrag im Verlauf; Text wird nur per textContent gesetzt (kein HTML aus fremden Daten). */
function createEntry(text, direction) {
  const item = el("li", `entry ${direction}`);
  const shortened = text.length > PREVIEW_CHARS;
  const body = el("pre", "entry-text", shortened ? `${text.slice(0, PREVIEW_CHARS)} …` : text);
  item.append(body);
  if (shortened) {
    item.append(el("p", "entry-note", t("shortened", { count: text.length.toLocaleString(locale()) })));
  }
  const meta = el("div", "entry-meta");
  const info = el("span", "entry-info", direction === "in" ? t("entryReceived") : "");
  const button = el("button", "secondary", t("copy"));
  button.type = "button";
  button.addEventListener("click", async () => {
    button.textContent = (await copyText(text)) ? t("copied") : t("copyFailed");
    setTimeout(() => (button.textContent = t("copy")), 1500);
  });
  meta.append(info, button);
  item.append(meta);
  return { item, info };
}

export function formatSize(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  const kb = bytes / 1024;
  if (kb < 1024) return `${kb.toLocaleString(locale(), { maximumFractionDigits: 0 })} KB`;
  return `${(kb / 1024).toLocaleString(locale(), { maximumFractionDigits: 1 })} MB`;
}

/**
 * Verlaufseintrag fuer eine Datei. blob: die Datei selbst (eigene oder
 * empfangene); empfangene bekommen einen Speichern-Link. Die Blob-URL bleibt
 * bestehen, solange die Seite offen ist, damit spaeter noch gespeichert werden kann.
 */
function createFileEntry({ name, type, blob }, direction) {
  const item = el("li", `entry file ${direction}`);
  const url = URL.createObjectURL(blob);
  if (isPreviewable(type)) {
    const img = el("img", "entry-preview");
    img.src = url;
    img.alt = name;
    // Defekte Bilddaten: lieber keine Vorschau als ein kaputtes Symbol.
    img.addEventListener("error", () => img.remove());
    item.append(img);
  }
  const line = el("p", "entry-file");
  line.append(el("span", "entry-name", name), el("span", "entry-size", formatSize(blob.size)));
  item.append(line);
  const meta = el("div", "entry-meta");
  const info = el("span", "entry-info", direction === "in" ? t("entryReceived") : "");
  meta.append(info);
  if (direction === "in") {
    const save = el("a", "button secondary", t("save"));
    save.href = url;
    save.download = name;
    meta.append(save);
  }
  item.append(meta);
  return { item, info };
}

/**
 * Verbindet Eingabefeld, Senden-Button, Dateiauswahl und Verlauf mit einem Kanal.
 * autoCopy: empfangenen Text sofort in die Zwischenablage legen (nur PC sinnvoll).
 * peerName: Bezeichnung der Gegenstelle fuer Wartehinweise.
 * senderName(deviceId): Name des Absenders fuer den Verlauf oder null, wenn
 * es nur eine Gegenstelle gibt.
 */
export function attachConversation(
  channel,
  { input, sendButton, fileButton, fileInput, history, error },
  { autoCopy, peerName, senderName = () => null },
) {
  // Noch nicht vollstaendig angekommene eigene Texte: id -> { info, percent, delivery }.
  const pending = new Map();
  let peers = 0;

  const describe = (entry) => {
    if (entry.delivery) return t("entryDeliveredPartial", entry.delivery);
    if (peers === 0) return t("entryWaiting", { peer: peerName });
    return entry.percent > 0 ? t("entrySendingPercent", { percent: entry.percent }) : t("entrySending");
  };

  /** "empfangen" bzw. "von Smartphone 2", falls es mehrere Absender gibt. */
  const receivedLabel = (from, copied) => {
    const name = senderName(from);
    if (name) return t(copied ? "entryReceivedFromCopied" : "entryReceivedFrom", { name });
    return t(copied ? "entryReceivedCopied" : "entryReceived");
  };

  const track = (id, entry) => {
    entry.percent = 0;
    entry.delivery = null;
    entry.info.textContent = describe(entry);
    pending.set(id, entry);
    history.prepend(entry.item);
  };

  // Komprimieren und Einlesen dauert einen Moment; Doppelklick verhindern.
  let busy = false;
  const exclusive = async (task) => {
    if (busy) return;
    busy = true;
    sendButton.disabled = fileButton.disabled = true;
    try {
      await task();
    } finally {
      busy = false;
      sendButton.disabled = fileButton.disabled = false;
    }
  };

  const send = () => {
    const text = input.value;
    error.textContent = "";
    if (!text.trim()) return;
    return exclusive(async () => {
      let id;
      try {
        id = await channel.sendText(text);
      } catch (err) {
        if (!(err instanceof TooLargeError)) throw err;
        error.textContent = t("textTooLong", { mb: MAX_MB });
        return;
      }
      track(id, createEntry(text, "out"));
      input.value = "";
    });
  };

  /** Schickt Dateien nacheinander; zu grosse werden gemeldet und uebersprungen. */
  const sendFiles = (files) => {
    error.textContent = "";
    return exclusive(async () => {
      const tooLarge = [];
      for (const file of files) {
        try {
          const id = await channel.sendFile(file);
          track(id, createFileEntry({ name: file.name, type: file.type, blob: file }, "out"));
        } catch (err) {
          if (!(err instanceof TooLargeError)) throw err;
          tooLarge.push(t("quoted", { name: file.name }));
        }
      }
      if (tooLarge.length > 0) error.textContent = t("filesTooLarge", { mb: MAX_MB, files: tooLarge.join(", ") });
    });
  };

  sendButton.addEventListener("click", send);
  fileButton.addEventListener("click", () => fileInput.click());
  fileInput.addEventListener("change", () => {
    const files = [...fileInput.files];
    // Zuruecksetzen, damit dieselbe Datei erneut gewaehlt werden kann.
    fileInput.value = "";
    if (files.length > 0) sendFiles(files);
  });
  input.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) send();
  });

  channel.addEventListener("progress", ({ detail }) => {
    const entry = pending.get(detail.id);
    if (!entry || detail.total < 2) return;
    // Wird nach Datenverlust neu gesendet, soll die Anzeige nicht zuruecklaufen.
    entry.percent = Math.max(entry.percent, Math.floor((detail.acked * 100) / detail.total));
    entry.info.textContent = describe(entry);
  });

  channel.addEventListener("peers", ({ detail }) => {
    peers = detail.count;
    for (const entry of pending.values()) entry.info.textContent = describe(entry);
  });

  channel.addEventListener("error", ({ detail }) => {
    error.textContent = t(detail.file ? "unreadableFile" : "unreadableText");
  });

  // Bei mehreren Zielgeraeten: anzeigen, wie viele den Text schon haben.
  channel.addEventListener("delivery", ({ detail }) => {
    const entry = pending.get(detail.id);
    if (!entry || detail.total < 2 || detail.delivered === detail.total) return;
    entry.delivery = { delivered: detail.delivered, total: detail.total };
    entry.info.textContent = describe(entry);
  });

  channel.addEventListener("ack", ({ detail }) => {
    const entry = pending.get(detail.id);
    if (!entry) return;
    pending.delete(detail.id);
    entry.info.textContent = t("entryDelivered");
    entry.item.classList.add("delivered");
  });

  channel.addEventListener("text", async ({ detail }) => {
    const entry = createEntry(detail.text, "in");
    entry.info.textContent = receivedLabel(detail.from, false);
    history.prepend(entry.item);
    if (autoCopy && document.hasFocus() && (await copyText(detail.text))) {
      entry.info.textContent = receivedLabel(detail.from, true);
    }
  });

  channel.addEventListener("file", ({ detail }) => {
    const entry = createFileEntry(detail, "in");
    entry.info.textContent = receivedLabel(detail.from, false);
    history.prepend(entry.item);
  });

  return { sendFiles };
}

/**
 * Dateien per Drag & Drop ins Fenster und per Strg+V (z. B. Screenshots)
 * senden. Funktioniert ohne HTTPS, weil beides ueber Ereignisse statt ueber
 * die Clipboard-API laeuft.
 */
export function attachFileDropAndPaste(sendFiles) {
  const hasFiles = (event) => event.dataTransfer?.types.includes("Files");
  // dragenter/dragleave feuern auch fuer Kindelemente; mitzaehlen.
  let depth = 0;
  const setDragging = (on) => document.body.classList.toggle("dragging", on);
  document.addEventListener("dragenter", (event) => {
    if (!hasFiles(event)) return;
    depth++;
    setDragging(true);
  });
  document.addEventListener("dragleave", (event) => {
    if (!hasFiles(event)) return;
    depth = Math.max(0, depth - 1);
    if (depth === 0) setDragging(false);
  });
  document.addEventListener("dragover", (event) => {
    // Ohne preventDefault oeffnet der Browser die Datei selbst.
    if (hasFiles(event)) event.preventDefault();
  });
  document.addEventListener("drop", (event) => {
    if (!hasFiles(event)) return;
    event.preventDefault();
    depth = 0;
    setDragging(false);
    const files = [...event.dataTransfer.files];
    if (files.length > 0) sendFiles(files);
  });

  document.addEventListener("paste", (event) => {
    const data = event.clipboardData;
    // Enthaelt die Zwischenablage auch Text (z. B. aus Office mit Bild), gilt der Text.
    if (!data || data.types.includes("text/plain")) return;
    const files = [...data.files].map(nameScreenshot);
    if (files.length === 0) return;
    event.preventDefault();
    sendFiles(files);
  });
}

/** Browser nennen eingefuegte Screenshots nur "image.png"; ein Zeitstempel ist hilfreicher. */
function nameScreenshot(file) {
  if (file.name !== "image.png") return file;
  const now = new Date();
  const pad = (n) => String(n).padStart(2, "0");
  const stamp = `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())} ${pad(now.getHours())}.${pad(now.getMinutes())}.${pad(now.getSeconds())}`;
  return new File([file], `${t("screenshotName", { stamp })}.png`, { type: file.type });
}

/** Statusanzeige fuer Server-Verbindung und Gegenstelle. */
export function attachStatus(channel, statusEl, peerName) {
  let online = false;
  let blocked = null;
  let peers = 0;
  const render = () => {
    if (blocked === "full") setStatus(statusEl, t("statusFull"), "error");
    else if (blocked === "replaced") setStatus(statusEl, t("statusReplaced"), "error");
    else if (!online) setStatus(statusEl, t("statusOffline"), "error");
    else if (peers > 1) setStatus(statusEl, t("statusConnectedCount", { count: peers }), "ok");
    else if (peers > 0) setStatus(statusEl, t("statusConnected", { peer: peerName }), "ok");
    else setStatus(statusEl, t("statusWaiting", { peer: peerName }), "wait");
  };
  channel.addEventListener("state", ({ detail }) => {
    online = detail.online;
    blocked = detail.blocked;
    render();
  });
  channel.addEventListener("peers", ({ detail }) => {
    peers = detail.count;
    render();
  });
  render();
}

/**
 * Blendet Elemente je nach Kopplungszustand ein: ".when-paired" nur mit
 * verbundener Gegenstelle, ".when-unpaired" nur ohne. Vor der ersten
 * Rueckmeldung des Servers bleiben beide verborgen (kein Flackern).
 */
export function attachPairedVisibility(channel, root = document) {
  channel.addEventListener("peers", ({ detail }) => {
    const paired = detail.count > 0;
    root.querySelectorAll(".when-paired").forEach((node) => (node.hidden = !paired));
    root.querySelectorAll(".when-unpaired").forEach((node) => (node.hidden = paired));
  });
}
