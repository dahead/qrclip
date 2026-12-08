// Umwandlung von Texten und Dateien in uebertragbare Bytes: optional
// komprimiert, in Teile zerlegt. Teile halten jeden WebSocket-Frame unter dem Server-Limit,
// sodass auch lange Texte uebertragen werden koennen, ohne dass der Server
// grosse Nachrichten puffern muss.

/** Obergrenze fuer Text (UTF-8) und Dateien, jeweils unkomprimiert. */
export const MAX_BYTES = 20 * 1024 * 1024;
/** Nutzdaten pro Teil; als Base64 samt Verschluesselung deutlich unter 1 MiB. */
export const PART_BYTES = 600 * 1024;
export const MAX_PARTS = Math.ceil(MAX_BYTES / PART_BYTES);

// "deflate" statt "deflate-raw": wird von mehr Browserversionen unterstuetzt.
// CompressionStream ist auch ohne HTTPS verfuegbar.
const FORMAT = "deflate";
// Kurze Texte lohnen den Aufwand nicht.
const MIN_COMPRESS_BYTES = 1024;

// Dateiformate, die schon komprimiert sind: Deflate kostet dort nur Rechenzeit.
const PACKED_TYPES = /^(image\/(?!svg|bmp)|video\/|audio\/|application\/(zip|gzip|x-7z|x-rar|x-xz|x-bzip2|zstd|pdf|epub|java-archive|vnd\.android|vnd\.openxmlformats|vnd\.oasis))/;
const PACKED_EXTENSIONS = /\.(jpe?g|png|gif|webp|heic|heif|avif|zip|gz|tgz|7z|rar|xz|bz2|zst|mp3|m4a|aac|ogg|opus|flac|mp4|m4v|mov|mkv|webm|pdf|epub|jar|apk|docx|xlsx|pptx|odt|ods|odp)$/i;
/** Laengen fuer Dateiname und -typ; mehr braucht niemand, und der Kopf bleibt klein. */
const MAX_NAME_CHARS = 200;
const MAX_TYPE_CHARS = 100;
// Nur diese Typen bekommt die empfangene Datei im Browser; alles andere
// (etwa text/html oder SVG mit Skripten) wird als neutrale Binaerdatei behandelt.
const PREVIEW_TYPES = new Set(["image/jpeg", "image/png", "image/gif", "image/webp", "image/avif", "image/bmp"]);

export class TooLargeError extends Error {}

const canCompress = typeof CompressionStream === "function";

/** Liefert { z, bytes }: z gibt an, ob die Bytes komprimiert sind. */
export async function encodeText(text) {
  return encodeBytes(new TextEncoder().encode(text), true);
}

/** Liest eine Datei; liefert { z, bytes, file } mit file = { name, type } fuer den Kopf. */
export async function encodeFile(file) {
  if (file.size > MAX_BYTES) throw new TooLargeError();
  const raw = new Uint8Array(await file.arrayBuffer());
  const meta = fileMeta({ name: file.name, type: file.type });
  const packed = PACKED_TYPES.test(meta.type) || PACKED_EXTENSIONS.test(meta.name);
  return { ...(await encodeBytes(raw, !packed)), file: meta };
}

async function encodeBytes(raw, compressible) {
  if (raw.length > MAX_BYTES) throw new TooLargeError();
  if (compressible && canCompress && raw.length >= MIN_COMPRESS_BYTES) {
    try {
      const packed = await pipe(raw, new CompressionStream(FORMAT), Infinity);
      if (packed.length < raw.length) return { z: true, bytes: packed };
    } catch {
      // Unkomprimiert senden.
    }
  }
  return { z: false, bytes: raw };
}

/** Gegenstueck zu encodeText/encodeFile; null bei defekten oder zu grossen Daten. */
export async function decodeBytes(bytes, z) {
  let raw = bytes;
  if (z) {
    if (typeof DecompressionStream !== "function") return null;
    try {
      raw = await pipe(bytes, new DecompressionStream(FORMAT), MAX_BYTES);
    } catch {
      return null;
    }
  }
  return raw.length > MAX_BYTES ? null : raw;
}

/**
 * Bereinigt Dateiname und -typ aus einem (auch fremden) Kopf: keine Pfade,
 * keine Steuerzeichen, begrenzte Laenge. Liefert null, wenn es keine Datei ist.
 */
export function fileMeta(f) {
  if (!f || typeof f !== "object") return null;
  const rawName = typeof f.name === "string" ? f.name : "";
  // Steuerzeichen sowie Pfad- und unter Windows verbotene Zeichen ersetzen.
  const name = rawName.replace(/[\u0000-\u001f\u007f/\\:*?"<>|]/g, "_").trim().slice(0, MAX_NAME_CHARS);
  const type = typeof f.type === "string" && /^[\w.+-]+\/[\w.+-]+$/.test(f.type) ? f.type.toLowerCase().slice(0, MAX_TYPE_CHARS) : "";
  return { name: name.replace(/^\.+/, "") || "datei", type };
}

/** Blob fuer eine empfangene Datei; nur unbedenkliche Bildtypen behalten ihren Typ. */
export function fileBlob(bytes, meta) {
  const type = PREVIEW_TYPES.has(meta.type) ? meta.type : "application/octet-stream";
  return new Blob([bytes], { type });
}

export function isPreviewable(type) {
  return PREVIEW_TYPES.has(type);
}

export function splitParts(bytes) {
  // Auch eine leere Datei braucht einen Teil, sonst kommt nie etwas an.
  if (bytes.length === 0) return [bytes];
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
      throw new TooLargeError();
    }
    chunks.push(value);
  }
  return concatBytes(chunks);
}
