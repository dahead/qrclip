// Umwandlung von Text in uebertragbare Bytes: UTF-8, optional komprimiert,
// in Teile zerlegt. Teile halten jeden WebSocket-Frame unter dem Server-Limit,
// sodass auch lange Texte uebertragen werden koennen, ohne dass der Server
// grosse Nachrichten puffern muss.

/** Obergrenze fuer den Text (UTF-8, unkomprimiert). */
export const MAX_TEXT_BYTES = 20 * 1024 * 1024;
/** Nutzdaten pro Teil; als Base64 samt Verschluesselung deutlich unter 1 MiB. */
export const PART_BYTES = 600 * 1024;
export const MAX_PARTS = Math.ceil(MAX_TEXT_BYTES / PART_BYTES);

// "deflate" statt "deflate-raw": wird von mehr Browserversionen unterstuetzt.
// CompressionStream ist auch ohne HTTPS verfuegbar.
const FORMAT = "deflate";
// Kurze Texte lohnen den Aufwand nicht.
const MIN_COMPRESS_BYTES = 1024;

export class TextTooLongError extends Error {}

const canCompress = typeof CompressionStream === "function";

/** Liefert { z, bytes }: z gibt an, ob die Bytes komprimiert sind. */
export async function encodeText(text) {
  const raw = new TextEncoder().encode(text);
  if (raw.length > MAX_TEXT_BYTES) throw new TextTooLongError();
  if (canCompress && raw.length >= MIN_COMPRESS_BYTES) {
    try {
      const packed = await pipe(raw, new CompressionStream(FORMAT), Infinity);
      if (packed.length < raw.length) return { z: true, bytes: packed };
    } catch {
      // Unkomprimiert senden.
    }
  }
  return { z: false, bytes: raw };
}

/** Gegenstueck zu encodeText; null bei defekten oder zu grossen Daten. */
export async function decodeText(bytes, z) {
  let raw = bytes;
  if (z) {
    if (typeof DecompressionStream !== "function") return null;
    try {
      raw = await pipe(bytes, new DecompressionStream(FORMAT), MAX_TEXT_BYTES);
    } catch {
      return null;
    }
  }
  if (raw.length > MAX_TEXT_BYTES) return null;
  return new TextDecoder().decode(raw);
}

export function splitParts(bytes) {
  const parts = [];
  for (let i = 0; i < bytes.length; i += PART_BYTES) parts.push(bytes.subarray(i, i + PART_BYTES));
  return parts;
}

export function concatBytes(chunks) {
  const total = chunks.reduce((sum, c) => sum + c.length, 0);
  const out = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    out.set(chunk, offset);
    offset += chunk.length;
  }
  return out;
}

/** Schickt Bytes durch einen Transform-Stream; bricht ab, wenn limit ueberschritten wird. */
async function pipe(bytes, stream, limit) {
  const writer = stream.writable.getWriter();
  // Fehler beim Schreiben zeigen sich auch beim Lesen; hier nur abfangen.
  writer.write(bytes).catch(() => {});
  writer.close().catch(() => {});
  const reader = stream.readable.getReader();
  const chunks = [];
  let total = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    total += value.length;
    if (total > limit) {
      reader.cancel().catch(() => {});
      throw new TextTooLongError();
    }
    chunks.push(value);
  }
  return concatBytes(chunks);
}
