// UI building blocks shared by the PC and phone pages.

import { MAX_BYTES, TooLargeError, isPreviewable } from "./codec.js";
import { locale, t } from "./i18n.js";

// Very long texts are shown truncated, since rendering megabytes in the
// history makes the page sluggish. Copying always takes the whole text.
const PREVIEW_CHARS = 10000;
const MAX_MB = MAX_BYTES / (1024 * 1024);

/** Without HTTPS this falls back to the older execCommand route. */
export async function copyText(text) {
  if (window.isSecureContext && navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      // Fails e.g. without focus or user gesture; try the fallback.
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

/** Text is set via textContent only: no HTML from foreign data. */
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
 * Received files get a save link. The blob URL is never revoked while the
 * page is open, so the file can still be saved later.
 */
function createFileEntry({ name, type, blob }, direction) {
  const item = el("li", `entry file ${direction}`);
  const url = URL.createObjectURL(blob);
  if (isPreviewable(type)) {
    const img = el("img", "entry-preview");
    img.src = url;
    img.alt = name;
    // Corrupt image data: better no preview than a broken icon.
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
 * autoCopy: put received text on the clipboard right away (only useful on the PC).
 * peerName: name of the other side, for waiting hints.
 * senderName(deviceId): sender name for the history, or null when there is
 * only one peer.
 */
export function attachConversation(
  channel,
  { input, sendButton, fileButton, fileInput, history, error },
  { autoCopy, peerName, senderName = () => null },
) {
  // Own texts not yet fully delivered: id -> { info, percent, delivery }.
  const pending = new Map();
  let peers = 0;

  const describe = (entry) => {
    if (entry.delivery) return t("entryDeliveredPartial", entry.delivery);
    if (peers === 0) return t("entryWaiting", { peer: peerName });
    return entry.percent > 0 ? t("entrySendingPercent", { percent: entry.percent }) : t("entrySending");
  };

  /** "received", or "from phone 2" when there are several senders. */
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

  // Reading and compressing takes a moment; prevent double submits.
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

  /** Files that are too large are reported and skipped. */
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
    // Reset so the same file can be picked again.
    fileInput.value = "";
    if (files.length > 0) sendFiles(files);
  });
  input.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) send();
  });

  channel.addEventListener("progress", ({ detail }) => {
    const entry = pending.get(detail.id);
    if (!entry || detail.total < 2) return;
    // A resend after data loss must not make the percentage go backwards.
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
 * Sends files dropped onto the window or pasted with Ctrl+V (e.g. screenshots).
 * Works without HTTPS, because both use events instead of the Clipboard API.
 */
export function attachFileDropAndPaste(sendFiles) {
  const hasFiles = (event) => event.dataTransfer?.types.includes("Files");
  // dragenter/dragleave also fire for child elements, hence the counter.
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
    // Without preventDefault the browser opens the file itself.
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
    // If the clipboard also holds text (e.g. Office content with an image), the text wins.
    if (!data || data.types.includes("text/plain")) return;
    const files = [...data.files].map(nameScreenshot);
    if (files.length === 0) return;
    event.preventDefault();
    sendFiles(files);
  });
}

/** Browsers name pasted screenshots just "image.png"; a timestamp is more useful. */
function nameScreenshot(file) {
  if (file.name !== "image.png") return file;
  const now = new Date();
  const pad = (n) => String(n).padStart(2, "0");
  const stamp = `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())} ${pad(now.getHours())}.${pad(now.getMinutes())}.${pad(now.getSeconds())}`;
  return new File([file], `${t("screenshotName", { stamp })}.png`, { type: file.type });
}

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
 * ".when-paired" shows only with a connected peer, ".when-unpaired" only
 * without. Both stay hidden until the server first answers, so nothing flickers.
 */
export function attachPairedVisibility(channel, root = document) {
  channel.addEventListener("peers", ({ detail }) => {
    const paired = detail.count > 0;
    root.querySelectorAll(".when-paired").forEach((node) => (node.hidden = !paired));
    root.querySelectorAll(".when-unpaired").forEach((node) => (node.hidden = paired));
  });
}
