// Ende-zu-Ende-Verschluesselung mit NaCl secretbox (XSalsa20-Poly1305).
// tweetnacl statt WebCrypto, weil crypto.subtle auf Smartphones nur ueber
// HTTPS verfuegbar ist und der Server auch per http:// im LAN laufen soll.
// crypto.getRandomValues (von tweetnacl genutzt) funktioniert auch ohne HTTPS.

const nacl = window.nacl;

const SID_BYTES = 16;
const KEY_BYTES = nacl.secretbox.keyLength;
const NONCE_BYTES = nacl.secretbox.nonceLength;
// Kleine Bloecke, damit String.fromCharCode(...) bei langen Texten nicht den Stack sprengt.
const CHUNK = 0x8000;

function bytesToBase64(bytes) {
  let binary = "";
  for (let i = 0; i < bytes.length; i += CHUNK) {
    binary += String.fromCharCode(...bytes.subarray(i, i + CHUNK));
  }
  return btoa(binary);
}

function base64ToBytes(b64) {
  const binary = atob(b64);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
  return bytes;
}

function toBase64Url(bytes) {
  return bytesToBase64(bytes).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function fromBase64Url(str) {
  if (!/^[A-Za-z0-9_-]+$/.test(str)) return null;
  const b64 = str.replace(/-/g, "+").replace(/_/g, "/");
  try {
    return base64ToBytes(b64 + "=".repeat((4 - (b64.length % 4)) % 4));
  } catch {
    return null;
  }
}

/** Neue Kopplung: Sitzungs-ID (sieht der Server) und Schluessel (sieht er nie). */
export function newPairing() {
  return {
    sid: toBase64Url(nacl.randomBytes(SID_BYTES)),
    key: toBase64Url(nacl.randomBytes(KEY_BYTES)),
  };
}

/** Format im URL-Fragment: "<sid>.<key>". Liefert null bei ungueltigen Daten. */
export function parsePairing(text) {
  const parts = (text || "").split(".");
  if (parts.length !== 2) return null;
  const [sid, key] = parts;
  const sidBytes = fromBase64Url(sid);
  const keyBytes = fromBase64Url(key);
  if (!sidBytes || sidBytes.length !== SID_BYTES) return null;
  if (!keyBytes || keyBytes.length !== KEY_BYTES) return null;
  return { sid, key };
}

export function formatPairing(pairing) {
  return `${pairing.sid}.${pairing.key}`;
}

export function keyBytesOf(pairing) {
  return fromBase64Url(pairing.key);
}

/** Verschluesselt ein Objekt; Ergebnis ist Base64(nonce || box). */
export function seal(keyBytes, payload) {
  const nonce = nacl.randomBytes(NONCE_BYTES);
  const plain = new TextEncoder().encode(JSON.stringify(payload));
  const box = nacl.secretbox(plain, nonce, keyBytes);
  const out = new Uint8Array(nonce.length + box.length);
  out.set(nonce);
  out.set(box, nonce.length);
  return bytesToBase64(out);
}

/** Entschluesselt und prueft die Integritaet; null bei Manipulation oder falschem Schluessel. */
export function open(keyBytes, data) {
  let bytes;
  try {
    bytes = base64ToBytes(data);
  } catch {
    return null;
  }
  if (bytes.length <= NONCE_BYTES) return null;
  const plain = nacl.secretbox.open(bytes.subarray(NONCE_BYTES), bytes.subarray(0, NONCE_BYTES), keyBytes);
  if (!plain) return null;
  try {
    return JSON.parse(new TextDecoder().decode(plain));
  } catch {
    return null;
  }
}

/** Kurze Zufalls-ID fuer Nachrichten (Empfangsbestaetigung, Duplikat-Erkennung). */
export function randomId() {
  return toBase64Url(nacl.randomBytes(9));
}
