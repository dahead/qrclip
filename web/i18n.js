// UI translation. English is the default and the fallback for missing keys;
// the language follows the browser settings.
//
// Static HTML text carries the key in data-i18n (text content),
// data-i18n-placeholder or data-i18n-aria-label. The HTML already holds the
// English text, so the page stays readable if loading the strings fails.

const LANGUAGES = ["en", "de"];
const FALLBACK = "en";

let language = FALLBACK;
let strings = {};
let fallback = {};

/** First supported language from the browser's list, e.g. "de-AT" -> "de". */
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

/** Also used for number formatting (toLocaleString). */
export function locale() {
  return language;
}

/** {name} is replaced by params.name. */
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
 * Until this finishes, CSS hides the content (data-i18n-pending) so English
 * does not flash up; if loading fails, the English text from the HTML stays.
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
