// End-to-end encryption with NaCl secretbox (XSalsa20-Poly1305).
// tweetnacl instead of WebCrypto, because crypto.subtle is only available over
// HTTPS and the server must also work via http:// in the LAN.
// crypto.getRandomValues (used by tweetnacl) works without HTTPS.

const nacl = window.nacl;

const SID_BYTES = 16;
const KEY_BYTES = nacl.secretbox.keyLength;
const NONCE_BYTES = nacl.secretbox.nonceLength;
// Small chunks so String.fromCharCode(...) does not blow the stack on long texts.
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

/** The server sees the session ID, never the key. */
export function newPairing() {
  return {
    sid: toBase64Url(nacl.randomBytes(SID_BYTES)),
    key: toBase64Url(nacl.randomBytes(KEY_BYTES)),
  };
}

/** Format in the URL fragment: "<sid>.<key>". Returns null for invalid input. */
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
// Headers are short control data, so a 2-byte length (64 KiB) is plenty.
const HEAD_LEN_BYTES = 2;
const MAX_HEAD_BYTES = 0xffff;

/**
 * Plaintext is header length (2 bytes) || header JSON || body, so binary data
 * does not have to be base64-encoded inside the JSON as well.
 * Returns base64(nonce || box).
 */
export function seal(keyBytes, header, body = EMPTY) {
  const head = new TextEncoder().encode(JSON.stringify(header));
  if (head.length > MAX_HEAD_BYTES) throw new RangeError("header too large");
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

/** Returns { header, body }, or null if tampered with or the key is wrong. */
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
 * Stored or new device ID. It lets the server recognize a reconnecting device
 * and replace its old connection instead of refusing it as another device.
 */
export function deviceIdFrom(storage, storageKey) {
  const stored = storage.getItem(storageKey);
  if (fromBase64Url(stored || "")?.length === DEVICE_ID_BYTES) return stored;
  const id = toBase64Url(nacl.randomBytes(DEVICE_ID_BYTES));
  storage.setItem(storageKey, id);
  return id;
}

/** Message ID for acknowledgements and duplicate detection. */
export function randomId() {
  return toBase64Url(nacl.randomBytes(9));
}
