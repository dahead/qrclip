// Gemeinsame Oberflaechen-Bausteine fuer PC- und Smartphone-Seite.

import { TextTooLongError } from "./channel.js";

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
  const body = el("pre", "entry-text", text);
  const meta = el("div", "entry-meta");
  const info = el("span", "entry-info", direction === "in" ? "empfangen" : "wird gesendet …");
  const button = el("button", "secondary", "Kopieren");
  button.type = "button";
  button.addEventListener("click", async () => {
    button.textContent = (await copyText(text)) ? "Kopiert ✓" : "Fehlgeschlagen";
    setTimeout(() => (button.textContent = "Kopieren"), 1500);
  });
  meta.append(info, button);
  item.append(body, meta);
  return { item, info };
}

/**
 * Verbindet Eingabefeld, Senden-Button und Verlauf mit einem Kanal.
 * autoCopy: empfangenen Text sofort in die Zwischenablage legen (nur PC sinnvoll).
 */
export function attachConversation(channel, { input, sendButton, history, error }, { autoCopy }) {
  const pending = new Map();

  const send = () => {
    const text = input.value;
    error.textContent = "";
    if (!text.trim()) return;
    let id;
    try {
      id = channel.sendText(text);
    } catch (err) {
      if (!(err instanceof TextTooLongError)) throw err;
      error.textContent = "Text ist zu lang.";
      return;
    }
    if (!id) {
      error.textContent = "Keine Verbindung – bitte kurz warten.";
      return;
    }
    const entry = createEntry(text, "out");
    pending.set(id, entry);
    history.prepend(entry.item);
    input.value = "";
  };

  sendButton.addEventListener("click", send);
  input.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) send();
  });

  channel.addEventListener("ack", ({ detail }) => {
    const entry = pending.get(detail.id);
    if (!entry) return;
    pending.delete(detail.id);
    entry.info.textContent = "angekommen ✓";
    entry.item.classList.add("delivered");
  });

  channel.addEventListener("text", async ({ detail }) => {
    const entry = createEntry(detail.text, "in");
    history.prepend(entry.item);
    if (autoCopy && document.hasFocus() && (await copyText(detail.text))) {
      entry.info.textContent = "empfangen – in Zwischenablage kopiert ✓";
    }
  });
}

/** Statusanzeige fuer Server-Verbindung und Gegenstelle. */
export function attachStatus(channel, statusEl, peerName) {
  let online = false;
  let peers = 0;
  const render = () => {
    if (!online) setStatus(statusEl, "Keine Verbindung zum Server – verbinde neu …", "error");
    else if (peers > 0) setStatus(statusEl, `${peerName} verbunden`, "ok");
    else setStatus(statusEl, `Warte auf ${peerName} …`, "wait");
  };
  channel.addEventListener("state", ({ detail }) => {
    online = detail.online;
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
