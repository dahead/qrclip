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

const EMPTY = new Uint8Array(0);
// Laengenfeld des Kopfes; Koepfe sind kurze Steuerdaten, 64 KiB reichen weit.
const HEAD_LEN_BYTES = 2;
const MAX_HEAD_BYTES = 0xffff;

/**
 * Verschluesselt einen Kopf (JSON) und optional Binaerdaten.
 * Klartext: Kopflaenge (2 Byte) || Kopf || Daten. So muessen Binaerdaten nicht
 * zusaetzlich als Base64 im JSON stecken. Ergebnis ist Base64(nonce || box).
 */
export function seal(keyBytes, header, body = EMPTY) {
  const head = new TextEncoder().encode(JSON.stringify(header));
  if (head.length > MAX_HEAD_BYTES) throw new RangeError("Kopf zu gross");
  const plain = new Uint8Array(HEAD_LEN_BYTES + head.length + body.length);
  new DataView(plain.buffer).setUint16(0, head.length);
  plain.set(head, HEAD_LEN_BYTES);
  plain.set(body, HEAD_LEN_BYTES + head.length);
  const nonce = nacl.randomBytes(NONCE_BYTES);
  const box = nacl.secretbox(plain, nonce, keyBytes);
  const out = new Uint8Array(nonce.length + box.length);
  out.set(nonce);
  out.set(box, nonce.length);
  return bytesToBase64(out);
}

/**
 * Entschluesselt und prueft die Integritaet.
 * Liefert { header, body } oder null bei Manipulation oder falschem Schluessel.
 */
export function open(keyBytes, data) {
  let bytes;
  try {
    bytes = base64ToBytes(data);
  } catch {
    return null;
  }
  if (bytes.length <= NONCE_BYTES) return null;
  const plain = nacl.secretbox.open(bytes.subarray(NONCE_BYTES), bytes.subarray(0, NONCE_BYTES), keyBytes);
  if (!plain || plain.length < HEAD_LEN_BYTES) return null;
  const headLen = new DataView(plain.buffer, plain.byteOffset).getUint16(0);
  if (plain.length < HEAD_LEN_BYTES + headLen) return null;
  try {
    const header = JSON.parse(new TextDecoder().decode(plain.subarray(HEAD_LEN_BYTES, HEAD_LEN_BYTES + headLen)));
    return { header, body: plain.subarray(HEAD_LEN_BYTES + headLen) };
  } catch {
    return null;
  }
}

const DEVICE_ID_BYTES = 16;

/**
 * Gespeicherte oder neue Geraete-ID. Damit erkennt der Server ein Geraet, das
 * sich neu verbindet, und ersetzt dessen alte Verbindung, statt es als drittes
 * Geraet abzuweisen.
 */
export function deviceIdFrom(storage, storageKey) {
  const stored = storage.getItem(storageKey);
  if (fromBase64Url(stored || "")?.length === DEVICE_ID_BYTES) return stored;
  const id = toBase64Url(nacl.randomBytes(DEVICE_ID_BYTES));
  storage.setItem(storageKey, id);
  return id;
}

/** Kurze Zufalls-ID fuer Nachrichten (Empfangsbestaetigung, Duplikat-Erkennung). */
export function randomId() {
  return toBase64Url(nacl.randomBytes(9));
}
