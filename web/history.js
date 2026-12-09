// History entries: one card per press of Send, holding its text and files,
// plus the full-screen viewer for the images in them.

import { isPreviewable } from "./codec.js";
import { locale, t } from "./i18n.js";
import { zipBlob } from "./zip.js";

// Very long texts are shown truncated, since rendering megabytes in the
// history makes the page sluggish. Copying always takes the whole text.
const PREVIEW_CHARS = 10000;
/** Horizontal finger travel that counts as a swipe rather than a tap. */
const SWIPE_PX = 50;
const SVG_NS = "http://www.w3.org/2000/svg";

export function el(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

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

/** Built node by node: the CSP rules out inline styles, and the stroke should follow the text color. */
function downloadIcon() {
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("aria-hidden", "true");
  const path = document.createElementNS(SVG_NS, "path");
  path.setAttribute("d", "M12 4v11m-4-4 4 4 4-4M5 20h14");
  svg.append(path);
  return svg;
}

function archiveName(date) {
  const pad = (n) => String(n).padStart(2, "0");
  const day = `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
  return `qrclip ${day} ${pad(date.getHours())}.${pad(date.getMinutes())}.${pad(date.getSeconds())}.zip`;
}

export function formatSize(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  const kb = bytes / 1024;
  if (kb < 1024) return `${kb.toLocaleString(locale(), { maximumFractionDigits: 0 })} KB`;
  return `${(kb / 1024).toLocaleString(locale(), { maximumFractionDigits: 1 })} MB`;
}

class ImageViewer {
  #dialog = el("dialog", "viewer");
  #image = el("img", "viewer-image");
  #previous = this.#control("viewer-previous", "‹", "previous", () => this.#step(-1));
  #next = this.#control("viewer-next", "›", "next", () => this.#step(1));
  #shown = null;

  constructor() {
    const close = this.#control("viewer-close", "×", "close", () => this.#dialog.close());
    this.#dialog.append(this.#image, this.#previous, this.#next, close);
    this.#dialog.addEventListener("click", () => this.#dialog.close());
    // On the document: hiding the focused arrow at either end moves the focus out of the dialog.
    document.addEventListener("keydown", (event) => {
      if (!this.#dialog.open) return;
      if (event.key === "ArrowLeft") this.#step(-1);
      if (event.key === "ArrowRight") this.#step(1);
    });
    let startX = null;
    this.#dialog.addEventListener("touchstart", (event) => {
      // Two fingers mean pinch zoom, not paging.
      startX = event.touches.length === 1 ? event.touches[0].clientX : null;
    });
    this.#dialog.addEventListener("touchend", (event) => {
      if (startX === null) return;
      const moved = event.changedTouches[0].clientX - startX;
      startX = null;
      if (Math.abs(moved) >= SWIPE_PX) this.#step(moved < 0 ? 1 : -1);
    });
    document.body.append(this.#dialog);
  }

  open(img) {
    this.#show(img);
    this.#dialog.showModal();
  }

  #control(className, symbol, labelKey, action) {
    const button = el("button", `secondary viewer-control ${className}`, symbol);
    button.type = "button";
    button.setAttribute("aria-label", t(labelKey));
    button.addEventListener("click", (event) => {
      // Otherwise the click also reaches the dialog and closes it.
      event.stopPropagation();
      action();
    });
    return button;
  }

  /** Looked up on every use, because the history keeps growing. */
  #images() {
    return [...document.querySelectorAll("img.enlargeable")];
  }

  #show(img) {
    const images = this.#images();
    const at = images.indexOf(img);
    this.#shown = img;
    this.#image.src = img.src;
    this.#image.alt = img.alt;
    this.#previous.hidden = at <= 0;
    this.#next.hidden = at < 0 || at >= images.length - 1;
  }

  #step(by) {
    const images = this.#images();
    const target = images[images.indexOf(this.#shown) + by];
    if (target) this.#show(target);
  }
}

let viewer = null;

function makeEnlargeable(img) {
  // Older browsers without <dialog> simply keep the small preview.
  if (typeof HTMLDialogElement !== "function") return;
  const open = () => {
    viewer ??= new ImageViewer();
    viewer.open(img);
  };
  img.classList.add("enlargeable");
  img.tabIndex = 0;
  img.addEventListener("click", open);
  img.addEventListener("keydown", (event) => {
    if (event.key === "Enter") open();
  });
}

/**
 * One history entry: everything that was sent with one press of Send. Parts
 * arrive in any order and are sorted by their place in the group. Text is set
 * via textContent only: no HTML from foreign data.
 */
export class Card {
  item;
  #incoming;
  #parts = el("div", "entry-parts");
  #meta = el("div", "entry-meta");
  #info = el("span", "entry-info");
  #delete = el("button", "secondary entry-delete", "×");
  #hasText = false;
  #received = [];
  #saveAll = null;
  #archiveUrl = null;
  #fileUrls = [];
  #disposed = false;

  /**
   * direction: "in" for received, "out" for own entries. onDelete() runs when
   * the user asks to delete the entry; the owner decides and calls dispose().
   */
  constructor(direction, onDelete) {
    this.#incoming = direction === "in";
    this.item = el("li", `entry ${direction}`);
    this.#delete.type = "button";
    this.#delete.title = t("deleteEntry");
    this.#delete.setAttribute("aria-label", t("deleteEntry"));
    this.#delete.addEventListener("click", onDelete);
    // Delete sits at the far left, away from the save and copy controls at
    // the right edge, so a thumb on a phone does not hit it by accident.
    this.#meta.append(this.#delete, this.#info);
    this.item.append(this.#parts, this.#meta);
  }

  /**
   * Takes the entry off the page and frees its files. Parts of the same group
   * that arrive later are dropped, so a deleted entry does not come back.
   */
  dispose() {
    this.#disposed = true;
    this.item.remove();
    this.#parts.replaceChildren();
    for (const url of this.#fileUrls) URL.revokeObjectURL(url);
    this.#fileUrls = [];
    this.#received = [];
    this.#forgetArchive();
  }

  get disposed() {
    return this.#disposed;
  }

  /** A card holds one text at most, since it has a single Copy button. */
  get hasText() {
    return this.#hasText;
  }

  setInfo(text) {
    this.#info.textContent = text;
  }

  markDelivered() {
    this.item.classList.add("delivered");
  }

  addText(text, index) {
    this.#hasText = true;
    if (this.#disposed) return;
    const part = el("div", "entry-part");
    const shortened = text.length > PREVIEW_CHARS;
    part.append(el("pre", "entry-text", shortened ? `${text.slice(0, PREVIEW_CHARS)} …` : text));
    if (shortened) {
      part.append(el("p", "entry-note", t("shortened", { count: text.length.toLocaleString(locale()) })));
    }
    this.#insert(part, index);

    const button = el("button", "secondary", t("copy"));
    button.type = "button";
    button.addEventListener("click", async () => {
      button.textContent = (await copyText(text)) ? t("copied") : t("copyFailed");
      setTimeout(() => (button.textContent = t("copy")), 1500);
    });
    this.#meta.append(button);
  }

  /**
   * Received files get a save link. The blob URL lives as long as the entry,
   * so the file can still be saved later.
   */
  addFile({ name, type, blob }, index) {
    if (this.#disposed) return;
    const part = el("div", "entry-part");
    const url = URL.createObjectURL(blob);
    this.#fileUrls.push(url);
    if (isPreviewable(type)) {
      const img = el("img", "entry-preview");
      img.src = url;
      img.alt = name;
      // Corrupt image data: better no preview than a broken icon.
      img.addEventListener("error", () => img.remove());
      makeEnlargeable(img);
      part.append(img);
    }
    const line = el("p", "entry-file");
    line.append(el("span", "entry-name", name), el("span", "entry-size", formatSize(blob.size)));
    if (this.#incoming) {
      const save = el("a", "button secondary icon");
      save.href = url;
      save.download = name;
      save.title = t("save");
      save.setAttribute("aria-label", t("saveNamed", { name }));
      save.append(downloadIcon());
      line.append(save);
      this.#received.push({ name, blob });
      this.#forgetArchive();
      if (this.#received.length > 1) this.#offerSaveAll();
    }
    part.append(line);
    this.#insert(part, index);
  }

  #offerSaveAll() {
    if (this.#saveAll) return;
    this.#saveAll = el("button", "secondary", t("saveAll"));
    this.#saveAll.type = "button";
    // One archive instead of one download per file: Safari cancels a running
    // download as soon as the page starts the next one.
    this.#saveAll.addEventListener("click", async () => {
      this.#saveAll.disabled = true;
      try {
        this.#archiveUrl ??= URL.createObjectURL(await zipBlob(this.#received));
        const link = el("a");
        link.href = this.#archiveUrl;
        link.download = archiveName(new Date());
        link.click();
      } finally {
        this.#saveAll.disabled = false;
      }
    });
    this.#info.after(this.#saveAll);
  }

  /** The archive is kept for repeated saves until another file arrives. */
  #forgetArchive() {
    if (this.#archiveUrl) URL.revokeObjectURL(this.#archiveUrl);
    this.#archiveUrl = null;
  }

  #insert(part, index) {
    part.dataset.index = String(index);
    const after = [...this.#parts.children].find((other) => Number(other.dataset.index) > index);
    this.#parts.insertBefore(part, after ?? null);
  }
}
