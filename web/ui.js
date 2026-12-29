// UI building blocks shared by the PC and phone pages.

import { MAX_BYTES, TooLargeError, isPreviewable } from "./codec.js";
import { confirmInPlace } from "./confirm.js";
import { Card, copyText, el, formatSize, showIcons } from "./history.js";
import { t } from "./i18n.js";

const MAX_MB = MAX_BYTES / (1024 * 1024);
const MS_PER_MINUTE = 60000;
/** From here on minutes say less than hours. */
const MINUTES_SHOWN_AS_HOURS = 90;
/** How often the time left on a limited entry is brought up to date. */
const LIMITED_REFRESH_MS = 30000;

export function setStatus(el, text, kind) {
  el.textContent = text;
  el.dataset.kind = kind;
}

class Attachment {
  constructor(file) {
    this.file = file;
    this.previewUrl = isPreviewable(file.type) ? URL.createObjectURL(file) : null;
  }

  release() {
    if (this.previewUrl) URL.revokeObjectURL(this.previewUrl);
  }
}

const TRASH_PATH = "M3 6h18M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2M10 11v6M14 11v6";
const PAPERCLIP_PATH = "M21.44 11.05l-9.19 9.19a6 6 0 0 1-8.49-8.49l8.57-8.57A4 4 0 1 1 18 8.84l-8.59 8.57a2 2 0 0 1-2.83-2.83l8.49-8.48";

/**
 * The files waiting in the composer. Nothing leaves the device until the
 * user sends, so a wrong pick can still be taken back.
 */
class AttachmentTray {
  #list;
  #items = new Map();
  #onChange;

  /** onChange: called whenever a file was added or taken out. */
  constructor(list, onChange) {
    this.#list = list;
    this.#onChange = onChange;
  }

  get isEmpty() {
    return this.#items.size === 0;
  }

  /** Returns the files refused for being too large. */
  add(files) {
    const refused = [];
    for (const file of files) {
      if (file.size > MAX_BYTES) refused.push(file);
      else this.#show(new Attachment(file));
    }
    return refused;
  }

  get files() {
    return [...this.#items.keys()].map((attachment) => attachment.file);
  }

  clear() {
    for (const attachment of [...this.#items.keys()]) this.#remove(attachment);
  }

  #show(attachment) {
    const { file, previewUrl } = attachment;
    const item = el("li", "attachment");
    if (previewUrl) {
      const img = el("img", "attachment-thumb");
      img.src = previewUrl;
      img.alt = "";
      img.addEventListener("error", () => img.remove());
      item.append(img);
    }
    const remove = el("button", "secondary", "×");
    remove.type = "button";
    remove.setAttribute("aria-label", t("removeAttachment", { name: file.name }));
    remove.addEventListener("click", () => this.#remove(attachment));
    item.append(el("span", "entry-name", file.name), el("span", "entry-size", formatSize(file.size)), remove);
    this.#items.set(attachment, item);
    this.#list.append(item);
    this.#list.hidden = false;
    this.#onChange();
  }

  #remove(attachment) {
    this.#items.get(attachment)?.remove();
    this.#items.delete(attachment);
    attachment.release();
    this.#list.hidden = this.isEmpty;
    this.#onChange();
  }
}

/**
 * autoCopy: put received text on the clipboard right away (only useful on the PC).
 * peerName: name of the other side, for waiting hints.
 * senderName(deviceId): sender name for the history, or null when there is
 * only one peer.
 */
export function attachConversation(
  channel,
  { input, attachments, sendButton, fileButton, fileInput, history, clearButton, error },
  { autoCopy, peerName, senderName = () => null },
) {
  // Own messages not yet delivered: message id -> { sending, message }, where
  // sending is { card, ids, messages } for one press of Send and message one
  // of its messages as { weight, fraction, delivery, done }.
  const pending = new Map();
  const unfinished = new Set();
  // Every entry on the page -> its sending for own entries, null for received ones.
  const cards = new Map();
  // Groups still missing parts: sender and group id -> { card, received, copied }.
  const incoming = new Map();
  const tray = new AttachmentTray(attachments, () => updateButtons());
  let peers = 0;
  // While the server limits the data volume: message id -> when it will
  // about have arrived (ms since the epoch).
  const arrivals = new Map();

  /** null unless the server's limit, not the line, decides how long the entry takes. */
  const describeLimited = ({ ids }) => {
    const left = Math.max(...ids.filter((id) => pending.has(id)).map((id) => arrivals.get(id) ?? 0)) - Date.now();
    if (!(left > 0)) return null;
    if (left < MS_PER_MINUTE) return t("entryLimitedSoon");
    const minutes = Math.round(left / MS_PER_MINUTE);
    if (minutes < MINUTES_SHOWN_AS_HOURS) return t("entryLimitedMinutes", { minutes });
    return t("entryLimitedHours", { hours: Math.round(minutes / 60) });
  };

  const show = (card, sending = null) => {
    cards.set(card, sending);
    history.prepend(card.item);
    clearButton.hidden = false;
  };

  /** An own entry that is still on its way is also taken out of the send queue. */
  const drop = (card) => {
    const sending = cards.get(card);
    if (sending && unfinished.delete(sending)) {
      channel.cancel(sending.ids);
      for (const id of sending.ids) pending.delete(id);
    }
    cards.delete(card);
    card.dispose();
    clearButton.hidden = cards.size === 0;
  };

  /** Deleting asks only if it stops something that is still on its way. */
  const deleteQuestion = (card) => (unfinished.has(cards.get(card)) ? t("deleteUndeliveredConfirm") : null);

  /** Names what would be lost, so the question is short when nothing is. */
  const clearQuestion = () => {
    const undelivered = unfinished.size > 0;
    const unsaved = [...cards.keys()].some((card) => card.hasUnsavedFiles);
    if (undelivered && unsaved) return t("clearHistoryConfirmBoth");
    if (undelivered) return t("clearHistoryConfirmPending");
    if (unsaved) return t("clearHistoryConfirmUnsaved");
    return t("clearHistoryConfirm");
  };

  showIcons(clearButton, [TRASH_PATH], t("clearHistory"));
  confirmInPlace(clearButton, clearQuestion, () => {
    for (const card of [...cards.keys()]) drop(card);
  });

  const describe = (sending) => {
    const { messages } = sending;
    if (messages.every((m) => m.done)) return t("entryDelivered");
    // With several devices: how many of them have everything.
    const total = Math.max(...messages.map((m) => m.delivery?.total ?? 0));
    const delivered = Math.min(...messages.map((m) => m.delivery?.delivered ?? 0));
    if (total > 1 && delivered > 0 && delivered < total) return t("entryDeliveredPartial", { delivered, total });
    if (peers === 0) return t("entryWaiting", { peer: peerName });
    const limited = describeLimited(sending);
    if (limited) return limited;
    const weight = messages.reduce((sum, m) => sum + m.weight, 0);
    const percent = Math.floor((100 * messages.reduce((sum, m) => sum + m.weight * m.fraction, 0)) / weight);
    return percent > 0 ? t("entrySendingPercent", { percent }) : t("entrySending");
  };

  const refresh = (sending) => {
    sending.card.setInfo(describe(sending));
    if (!sending.messages.every((m) => m.done)) return;
    sending.card.markDelivered();
    unfinished.delete(sending);
  };

  /** "received", or "from phone 2" when there are several senders. */
  const receivedLabel = (from, copied) => {
    const name = senderName(from);
    if (name) return t(copied ? "entryReceivedFromCopied" : "entryReceivedFrom", { name });
    return t(copied ? "entryReceivedCopied" : "entryReceived");
  };

  /** The card a received message belongs to, created on the group's first message. */
  const cardFor = ({ from, group }, isText) => {
    const key = `${from} ${group.id}`;
    let entry = incoming.get(key);
    if (!entry || (isText && entry.card.hasText)) {
      const card = new Card("in", () => deleteQuestion(card), () => drop(card));
      entry = { card, received: 0, copied: false };
      incoming.set(key, entry);
      show(card);
    }
    entry.received++;
    const complete = entry.received >= group.size;
    if (complete) incoming.delete(key);
    const label = () =>
      entry.card.setInfo(complete ? receivedLabel(from, entry.copied) : t("entryReceiving", { received: entry.received, total: group.size }));
    label();
    return { entry, label };
  };

  // The field grows with its text up to the CSS max-height. The height is set
  // through the CSSOM, which the CSP allows, unlike style attributes.
  const fitInput = () => {
    input.style.height = "auto";
    input.style.height = `${input.scrollHeight + input.offsetHeight - input.clientHeight}px`;
  };
  input.addEventListener("input", fitInput);

  // Reading and compressing takes a moment; prevent double submits.
  let busy = false;
  const nothingToSend = () => !input.value.trim() && tray.isEmpty;
  const updateButtons = () => {
    sendButton.disabled = busy || nothingToSend();
    fileButton.disabled = busy;
  };
  input.addEventListener("input", updateButtons);
  updateButtons();
  const exclusive = async (task) => {
    if (busy) return;
    busy = true;
    updateButtons();
    try {
      await task();
    } finally {
      busy = false;
      updateButtons();
    }
  };

  const send = () => {
    const text = input.value.trim() ? input.value : "";
    const files = tray.files;
    error.textContent = "";
    if (nothingToSend()) return;
    return exclusive(async () => {
      let ids;
      try {
        ids = await channel.send(text, files);
      } catch (err) {
        // Files were checked when they were picked, so this is the text.
        if (!(err instanceof TooLargeError)) throw err;
        error.textContent = t("textTooLong", { mb: MAX_MB });
        return;
      }
      const card = new Card("out", () => deleteQuestion(card), () => drop(card));
      if (text) card.addText(text, 0);
      files.forEach((file, i) => card.addFile({ name: file.name, type: file.type, blob: file }, i + 1));
      // Rough sizes are enough to weigh the progress of each message.
      const weights = [...(text ? [text.length] : []), ...files.map((file) => file.size)];
      const sending = { card, ids, messages: weights.map((bytes) => ({ weight: Math.max(1, bytes), fraction: 0, delivery: null, done: false })) };
      ids.forEach((id, i) => pending.set(id, { sending, message: sending.messages[i] }));
      unfinished.add(sending);
      refresh(sending);
      show(card, sending);
      input.value = "";
      fitInput();
      tray.clear();
    });
  };

  const addFiles = (files) => {
    const refused = tray.add(files).map((file) => t("quoted", { name: file.name }));
    error.textContent = refused.length > 0 ? t("filesTooLarge", { mb: MAX_MB, files: refused.join(", ") }) : "";
  };

  sendButton.addEventListener("click", send);
  showIcons(fileButton, [PAPERCLIP_PATH], t("file"));
  fileButton.addEventListener("click", () => fileInput.click());
  fileInput.addEventListener("change", () => {
    const files = [...fileInput.files];
    // Reset so the same file can be picked again.
    fileInput.value = "";
    if (files.length > 0) addFiles(files);
  });
  input.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) send();
  });

  channel.addEventListener("progress", ({ detail }) => {
    const entry = pending.get(detail.id);
    if (!entry || detail.total < 2) return;
    // A resend after data loss must not make the percentage go backwards.
    entry.message.fraction = Math.max(entry.message.fraction, detail.acked / detail.total);
    refresh(entry.sending);
  });

  channel.addEventListener("peers", ({ detail }) => {
    peers = detail.count;
    // Without a peer a message waits in the queue, and the button says so
    // before the press instead of the entry after it.
    sendButton.textContent = peers > 0 ? t("send") : t("sendLater");
    sendButton.classList.toggle("deferred", peers === 0);
    for (const sending of unfinished) refresh(sending);
  });

  channel.addEventListener("error", ({ detail }) => {
    error.textContent = t(detail.file ? "unreadableFile" : "unreadableText");
  });

  channel.addEventListener("delivery", ({ detail }) => {
    const entry = pending.get(detail.id);
    if (!entry) return;
    entry.message.delivery = { delivered: detail.delivered, total: detail.total };
    refresh(entry.sending);
  });

  channel.addEventListener("forecast", ({ detail }) => {
    for (const { id, at } of detail.arrivals) arrivals.set(id, at);
    for (const sending of unfinished) refresh(sending);
  });
  // The time left shrinks also while no part arrives.
  setInterval(() => {
    if (arrivals.size > 0) for (const sending of unfinished) refresh(sending);
  }, LIMITED_REFRESH_MS);

  channel.addEventListener("ack", ({ detail }) => {
    const entry = pending.get(detail.id);
    arrivals.delete(detail.id);
    if (!entry) return;
    pending.delete(detail.id);
    entry.message.done = true;
    entry.message.fraction = 1;
    refresh(entry.sending);
  });

  channel.addEventListener("text", async ({ detail }) => {
    const { entry, label } = cardFor(detail, true);
    entry.card.addText(detail.text, detail.group.index);
    if (autoCopy && !entry.card.disposed && document.hasFocus() && (await copyText(detail.text))) {
      entry.copied = true;
      entry.card.markCopied();
      label();
    }
  });

  channel.addEventListener("file", ({ detail }) => {
    const { entry } = cardFor(detail, false);
    entry.card.addFile(detail, detail.group.index);
  });

  return { addFiles };
}

/**
 * Takes files dropped onto the window or pasted with Ctrl+V (e.g. screenshots).
 * Works without HTTPS, because both use events instead of the Clipboard API.
 */
export function attachFileDropAndPaste(addFiles) {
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
    if (files.length > 0) addFiles(files);
  });

  document.addEventListener("paste", (event) => {
    const data = event.clipboardData;
    // If the clipboard also holds text (e.g. Office content with an image), the text wins.
    if (!data || data.types.includes("text/plain")) return;
    const files = [...data.files].map(nameScreenshot);
    if (files.length === 0) return;
    event.preventDefault();
    addFiles(files);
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
    else if (blocked === "knocking") setStatus(statusEl, t("statusKnocking"), "wait");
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
