// History entries: one card per press of Send, holding its text and files,
// plus the full-screen viewer for the images in them.

import { isPreviewable } from "./codec.js";
import { confirmInPlace } from "./confirm.js";
import { locale, t } from "./i18n.js";
import { zipBlob } from "./zip.js";

// Very long texts are shown truncated, since rendering megabytes in the
// history makes the page sluggish. Copying always takes the whole text.
const PREVIEW_CHARS = 10000;
/** Horizontal finger travel that counts as a swipe rather than a tap. */
const SWIPE_PX = 50;
/** A touchpad sends a stream of wheel events per gesture; one image per this many ms. */
const WHEEL_STEP_MS = 250;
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

/** Three finder squares and a few dots: reads as a QR code at icon size. */
export const QR_ICON_PATH = "M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4zM15 15h.01M19.5 15h.01M15 19.5h.01M19.5 19.5h.01";
/** A chain link that came apart: ending a pairing, on either side. */
export const UNLINK_PATH =
  "M18.84 12.25l1.72-1.71h-.02a5.004 5.004 0 0 0-.12-7.07 5.006 5.006 0 0 0-6.95 0l-1.72 1.71M5.17 11.75l-1.71 1.71a5.004 5.004 0 0 0 .12 7.07 5.006 5.006 0 0 0 6.95 0l1.71-1.71M8 2v3M2 8h3M16 19v3M19 16h3";
/** Two overlapping sheets. */
const COPY_PATH = "M10 8h10a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H10a2 2 0 0 1-2-2V10a2 2 0 0 1 2-2zM4 16a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2";
const DOWNLOAD_PATH = "M12 4v11m-4-4 4 4 4-4M5 20h14";
/** The download arrow above two trays: several files at once. */
const DOWNLOAD_ALL_PATH = "M12 3v10m-4-4 4 4 4-4M5 17h14M5 21h14";
const CHECK_PATH = "M5 12.5l4.5 4.5L19 7";

/** Built node by node: the CSP rules out inline styles, and the stroke should follow the text color. */
export function icon(pathData) {
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("aria-hidden", "true");
  const path = document.createElementNS(SVG_NS, "path");
  path.setAttribute("d", pathData);
  svg.append(path);
  return svg;
}

/**
 * A button that shows icons instead of its name, to keep a row short. The
 * name stays available as tooltip (or a longer hint) and for screen readers.
 */
export function showIcons(button, paths, name, hint = name) {
  button.replaceChildren(...paths.map(icon));
  button.title = hint;
  button.setAttribute("aria-label", name);
}

/** A state that needs words replaces the icons for as long as it lasts. */
export function showText(button, text, hint = "") {
  button.textContent = text;
  button.title = hint;
  button.removeAttribute("aria-label");
}

/**
 * The save link of one received file. It remembers that it was used, so the
 * user sees which files are safe and is warned only about the others. A click
 * counts as saved: the page cannot learn whether the download was finished.
 */
class SaveLink {
  element = el("a", "button secondary icon");
  #saved = false;

  constructor(url, name) {
    this.element.href = url;
    this.element.download = name;
    this.element.title = t("save");
    this.element.setAttribute("aria-label", t("saveNamed", { name }));
    this.element.append(icon(DOWNLOAD_PATH));
    this.element.addEventListener("click", () => this.markSaved());
  }

  get saved() {
    return this.#saved;
  }

  /** The link keeps working, so a file can be saved again. */
  markSaved() {
    if (this.#saved) return;
    this.#saved = true;
    this.element.classList.add("saved");
    this.element.title = t("saved");
    this.element.replaceChildren(icon(CHECK_PATH));
  }
}

/** How long a failed copy shows before the button returns to normal. */
const COPY_FAILURE_MS = 1500;

/**
 * The Copy button of one text. Only the button whose text was copied last
 * keeps its check mark, so the history shows which entry is on the clipboard.
 * A copy made in another program goes unnoticed: without HTTPS the page
 * cannot read the clipboard.
 */
class CopyButton {
  static #holder = null;
  element = el("button", "secondary with-icon");
  #text;
  #failureTimer = null;

  constructor(text) {
    this.#text = text;
    this.element.type = "button";
    this.#render();
    this.element.addEventListener("click", async () => {
      if (await copyText(this.#text)) this.markCopied();
      else this.#showFailure();
    });
  }

  /** The clipboard got other content from this page, so no button holds it. */
  static release() {
    const holder = CopyButton.#holder;
    CopyButton.#holder = null;
    holder?.#render();
  }

  /** Also for texts the page put on the clipboard without a click. */
  markCopied() {
    const previous = CopyButton.#holder;
    CopyButton.#holder = this;
    if (previous !== this) previous?.#render();
    this.#render();
  }

  #showFailure() {
    clearTimeout(this.#failureTimer);
    this.element.classList.remove("copied");
    showText(this.element, t("copyFailed"));
    this.#failureTimer = setTimeout(() => this.#render(), COPY_FAILURE_MS);
  }

  #render() {
    clearTimeout(this.#failureTimer);
    const holds = CopyButton.#holder === this;
    this.element.classList.toggle("copied", holds);
    if (holds) showText(this.element, t("copied"));
    else showIcons(this.element, [COPY_PATH], t("copy"));
  }
}

// Selecting and copying or cutting something on the page replaces what a
// button had put on the clipboard. The fallback copy route fires this event
// too, right before its own button takes the mark.
for (const type of ["copy", "cut"]) document.addEventListener(type, () => CopyButton.release());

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
  #name = el("span", "viewer-name");
  #position = el("span", "viewer-position");
  #shown = null;

  constructor() {
    const caption = el("p", "viewer-caption");
    caption.append(this.#name, this.#position);
    const close = this.#control("viewer-close", "×", "close", () => this.#dialog.close());
    this.#dialog.append(this.#image, this.#previous, this.#next, close, caption);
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
    let wheelBlockedUntil = 0;
    this.#dialog.addEventListener(
      "wheel",
      (event) => {
        // Ctrl+wheel is the browser's zoom, also for a pinch on a touchpad.
        if (event.ctrlKey) return;
        // Otherwise the page behind the viewer scrolls.
        event.preventDefault();
        const delta = Math.abs(event.deltaY) >= Math.abs(event.deltaX) ? event.deltaY : event.deltaX;
        if (delta === 0 || event.timeStamp < wheelBlockedUntil) return;
        wheelBlockedUntil = event.timeStamp + WHEEL_STEP_MS;
        this.#step(delta > 0 ? 1 : -1);
      },
      { passive: false },
    );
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

  /**
   * The images sent together with the given one: paging stays within one
   * history entry, so the position tells something the user can see on the
   * page. Looked up on every use, because an entry still grows while its
   * files arrive.
   */
  #siblings(img) {
    return [...(img.closest(".entry") ?? document).querySelectorAll("img.enlargeable")];
  }

  #show(img) {
    const images = this.#siblings(img);
    const at = images.indexOf(img);
    this.#shown = img;
    this.#image.src = img.src;
    this.#image.alt = img.alt;
    this.#name.textContent = img.alt;
    // A lone image has no place in a row worth telling.
    this.#position.textContent = images.length > 1 && at >= 0 ? `${at + 1} / ${images.length}` : "";
    this.#previous.hidden = at <= 0;
    this.#next.hidden = at < 0 || at >= images.length - 1;
  }

  #step(by) {
    const images = this.#siblings(this.#shown);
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
  #copyButton = null;
  #received = [];
  #saveLinks = [];
  #saveAll = null;
  #archiveUrl = null;
  #fileUrls = [];
  #disposed = false;

  /**
   * direction: "in" for received, "out" for own entries. deleteQuestion()
   * returns what to ask before deleting, or null if nothing would be lost;
   * onDelete() runs once the user is sure, and the owner then calls dispose().
   */
  constructor(direction, deleteQuestion, onDelete) {
    this.#incoming = direction === "in";
    this.item = el("li", `entry ${direction}`);
    this.#delete.type = "button";
    this.#delete.title = t("deleteEntry");
    this.#delete.setAttribute("aria-label", t("deleteEntry"));
    confirmInPlace(this.#delete, deleteQuestion, onDelete);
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
    this.#saveLinks = [];
    this.#forgetArchive();
  }

  get disposed() {
    return this.#disposed;
  }

  /** Received files that exist only on this page so far. */
  get hasUnsavedFiles() {
    return this.#saveLinks.some((link) => !link.saved);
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

  /** The entry's text was put on the clipboard without its Copy button. */
  markCopied() {
    this.#copyButton?.markCopied();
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

    this.#copyButton = new CopyButton(text);
    this.#meta.append(this.#copyButton.element);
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
      const save = new SaveLink(url, name);
      this.#saveLinks.push(save);
      line.append(save.element);
      this.#received.push({ name, blob });
      this.#forgetArchive();
      if (this.#received.length > 1) this.#offerSaveAll();
    }
    part.append(line);
    this.#insert(part, index);
  }

  #offerSaveAll() {
    if (this.#saveAll) return;
    this.#saveAll = el("button", "secondary with-icon");
    showIcons(this.#saveAll, [DOWNLOAD_ALL_PATH], t("saveAll"));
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
        for (const save of this.#saveLinks) save.markSaved();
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
