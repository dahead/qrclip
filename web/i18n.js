// Uebersetzung der Oberflaeche. Englisch ist Vorgabe und Rueckfall fuer
// fehlende Schluessel; die Sprache folgt den Browser-Einstellungen.
//
// Statische Texte im HTML tragen data-i18n (Textinhalt), data-i18n-placeholder
// oder data-i18n-aria-label mit dem Schluessel. Das HTML enthaelt bereits den
// englischen Text, damit die Seite auch ohne geladene Uebersetzung lesbar ist.

const LANGUAGES = ["en", "de"];
const FALLBACK = "en";

let language = FALLBACK;
let strings = {};
let fallback = {};

/** Erste unterstuetzte Sprache aus der Browser-Liste, z. B. "de-AT" -> "de". */
export function detectLanguage(preferred = navigator.languages ?? [navigator.language]) {
  for (const tag of preferred) {
    const base = String(tag).toLowerCase().split("-")[0];
    if (LANGUAGES.includes(base)) return base;
  }
  return FALLBACK;
}

async function load(code) {
  const response = await fetch(`/assets/i18n/${code}.json`);
  if (!response.ok) throw new Error(`i18n ${code}: ${response.status}`);
  return response.json();
}

/** Aktuelle Sprache, auch fuer Zahlenformate (toLocaleString). */
export function locale() {
  return language;
}

/** Text zum Schluessel; {name} wird durch params.name ersetzt. */
export function t(key, params = {}) {
  const text = strings[key] ?? fallback[key] ?? key;
  return text.replace(/\{(\w+)\}/g, (match, name) => (name in params ? String(params[name]) : match));
}

function translatePage(root) {
  root.querySelectorAll("[data-i18n]").forEach((node) => (node.textContent = t(node.dataset.i18n)));
  root.querySelectorAll("[data-i18n-placeholder]").forEach((node) => (node.placeholder = t(node.dataset.i18nPlaceholder)));
  root.querySelectorAll("[data-i18n-aria-label]").forEach((node) => node.setAttribute("aria-label", t(node.dataset.i18nAriaLabel)));
}

/**
 * Laedt die Uebersetzung und uebersetzt die Seite. Bis dahin ist der Inhalt
 * per CSS unsichtbar (data-i18n-pending), damit nicht kurz Englisch aufblitzt;
 * scheitert das Laden, bleibt der englische Text aus dem HTML stehen.
 */
export async function initI18n(root = document) {
  language = detectLanguage();
  try {
    fallback = await load(FALLBACK);
    strings = language === FALLBACK ? fallback : await load(language);
  } catch {
    language = FALLBACK;
    strings = fallback;
  }
  document.documentElement.lang = language;
  translatePage(root);
  document.documentElement.removeAttribute("data-i18n-pending");
}
