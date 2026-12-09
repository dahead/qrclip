// Turns texts and files into transferable bytes, optionally compressed and
// split into parts. Parts keep every WebSocket frame below the server limit,
// so long texts get through without the server buffering large messages.

/** Per text or file, uncompressed. Small because phones hold everything in memory. */
export const MAX_BYTES = 20 * 1024 * 1024;
/** Payload per part; encrypted and as base64 still well below 1 MiB. */
export const PART_BYTES = 600 * 1024;
export const MAX_PARTS = Math.ceil(MAX_BYTES / PART_BYTES);

// "deflate" rather than "deflate-raw": more browser versions support it.
// CompressionStream also works without HTTPS.
const FORMAT = "deflate";
// Short texts are not worth the effort.
const MIN_COMPRESS_BYTES = 1024;

// Already compressed formats: deflate would only burn CPU time.
const PACKED_TYPES = /^(image\/(?!svg|bmp)|video\/|audio\/|application\/(zip|gzip|x-7z|x-rar|x-xz|x-bzip2|zstd|pdf|epub|java-archive|vnd\.android|vnd\.openxmlformats|vnd\.oasis))/;
const PACKED_EXTENSIONS = /\.(jpe?g|png|gif|webp|heic|heif|avif|zip|gz|tgz|7z|rar|xz|bz2|zst|mp3|m4a|aac|ogg|opus|flac|mp4|m4v|mov|mkv|webm|pdf|epub|jar|apk|docx|xlsx|pptx|odt|ods|odp)$/i;
/** Nobody needs longer names or types, and the header stays small. */
const MAX_NAME_CHARS = 200;
const MAX_TYPE_CHARS = 100;
const MAX_GROUP_ID_CHARS = 64;
/** More than anyone sends with one press; guards the receiver's bookkeeping. */
const MAX_GROUP_SIZE = 1000;
// Only these types are kept for received files; everything else (e.g. text/html
// or SVG with scripts) is treated as a neutral binary file.
const PREVIEW_TYPES = new Set(["image/jpeg", "image/png", "image/gif", "image/webp", "image/avif", "image/bmp"]);

export class TooLargeError extends Error {}

const canCompress = typeof CompressionStream === "function";

/** Returns { z, bytes }; z tells whether the bytes are compressed. */
export async function encodeText(text) {
  return encodeBytes(new TextEncoder().encode(text), true);
}

/** Returns { z, bytes, file } with file = { name, type } for the header. */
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
      // Send uncompressed instead.
    }
  }
  return { z: false, bytes: raw };
}

/** Counterpart of encodeText/encodeFile; null for corrupt or oversized data. */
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
 * Sanitizes file name and type from a header that may come from anyone: no
 * paths, no control characters, bounded length. Returns null if it is no file.
 */
export function fileMeta(f) {
  if (!f || typeof f !== "object") return null;
  const rawName = typeof f.name === "string" ? f.name : "";
  // Replaces control characters, path separators and characters Windows forbids.
  const name = rawName.replace(/[\u0000-\u001f\u007f/\\:*?"<>|]/g, "_").trim().slice(0, MAX_NAME_CHARS);
  const type = typeof f.type === "string" && /^[\w.+-]+\/[\w.+-]+$/.test(f.type) ? f.type.toLowerCase().slice(0, MAX_TYPE_CHARS) : "";
  return { name: name.replace(/^\.+/, "") || "file", type };
}

/**
 * Place of a message among those sent together, from a header that may come
 * from anyone. Returns { id, index, size }; without a valid group the message
 * stands alone.
 */
export function groupSlot(g, messageId) {
  const alone = { id: messageId, index: 0, size: 1 };
  if (!g || typeof g !== "object") return alone;
  const { id, i, n } = g;
  if (typeof id !== "string" || id.length === 0 || id.length > MAX_GROUP_ID_CHARS) return alone;
  if (!Number.isInteger(n) || n < 1 || n > MAX_GROUP_SIZE) return alone;
  if (!Number.isInteger(i) || i < 0 || i >= n) return alone;
  return { id, index: i, size: n };
}

/** Only harmless image types keep their MIME type. */
export function fileBlob(bytes, meta) {
  const type = PREVIEW_TYPES.has(meta.type) ? meta.type : "application/octet-stream";
  return new Blob([bytes], { type });
}

export function isPreviewable(type) {
  return PREVIEW_TYPES.has(type);
}

export function splitParts(bytes) {
  // An empty file still needs one part, otherwise nothing ever arrives.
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

/** Throws TooLargeError once the output exceeds limit. */
async function pipe(bytes, stream, limit) {
  const writer = stream.writable.getWriter();
  // Write errors also surface when reading, so they are only swallowed here.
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
