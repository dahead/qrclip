// Minimal ZIP writer: entries are stored without compression, since what gets
// bundled here is mostly images that are compressed already.

const LOCAL_HEADER = 0x04034b50;
const CENTRAL_HEADER = 0x02014b50;
const END_OF_DIRECTORY = 0x06054b50;
const VERSION = 20;
/** Bit 11: file names are UTF-8. */
const FLAGS = 0x0800;
/** The classic format keeps sizes and offsets in 32 bits and the entry count in 16. */
const MAX_OFFSET = 0xffffffff;
const MAX_ENTRIES = 0xffff;

const CRC_TABLE = new Uint32Array(256).map((_, n) => {
  let c = n;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c;
});

function crc32(bytes) {
  let crc = 0xffffffff;
  for (const byte of bytes) crc = CRC_TABLE[(crc ^ byte) & 0xff] ^ (crc >>> 8);
  return (crc ^ 0xffffffff) >>> 0;
}

/** MS-DOS format, which only knows even seconds and years from 1980. */
function dosDateTime(date) {
  const time = (date.getHours() << 11) | (date.getMinutes() << 5) | (date.getSeconds() >> 1);
  const day = ((Math.max(1980, date.getFullYear()) - 1980) << 9) | ((date.getMonth() + 1) << 5) | date.getDate();
  return { time, day };
}

/** Unpacking would overwrite files of the same name, so later ones become "name (2).ext". */
function uniqueNames(names) {
  const taken = new Set();
  return names.map((name) => {
    const dot = name.lastIndexOf(".");
    const [stem, extension] = dot > 0 ? [name.slice(0, dot), name.slice(dot)] : [name, ""];
    let candidate = name;
    for (let n = 2; taken.has(candidate.toLowerCase()); n++) candidate = `${stem} (${n})${extension}`;
    taken.add(candidate.toLowerCase());
    return candidate;
  });
}

/** Fields shared by an entry's local header and its record in the central directory. */
function writeCommon(view, at, { crc, size, name }, { time, day }) {
  view.setUint16(at, VERSION, true);
  view.setUint16(at + 2, FLAGS, true);
  view.setUint16(at + 4, 0, true);
  view.setUint16(at + 6, time, true);
  view.setUint16(at + 8, day, true);
  view.setUint32(at + 10, crc, true);
  view.setUint32(at + 14, size, true);
  view.setUint32(at + 18, size, true);
  view.setUint16(at + 22, name.length, true);
}

/**
 * files: [{ name, blob }]. Returns a Blob that references the given blobs
 * instead of copying them. Throws RangeError beyond the limits of the format.
 */
export async function zipBlob(files) {
  if (files.length > MAX_ENTRIES) throw new RangeError("too many files for a ZIP archive");
  const stamp = dosDateTime(new Date());
  const names = uniqueNames(files.map((file) => file.name));
  const parts = [];
  const directory = [];
  let offset = 0;
  for (const [i, { blob }] of files.entries()) {
    const entry = { crc: crc32(new Uint8Array(await blob.arrayBuffer())), size: blob.size, name: new TextEncoder().encode(names[i]) };
    const local = new Uint8Array(30 + entry.name.length);
    const localView = new DataView(local.buffer);
    localView.setUint32(0, LOCAL_HEADER, true);
    writeCommon(localView, 4, entry, stamp);
    local.set(entry.name, 30);

    const central = new Uint8Array(46 + entry.name.length);
    const centralView = new DataView(central.buffer);
    centralView.setUint32(0, CENTRAL_HEADER, true);
    centralView.setUint16(4, VERSION, true);
    writeCommon(centralView, 6, entry, stamp);
    centralView.setUint32(42, offset, true);
    central.set(entry.name, 46);

    parts.push(local, blob);
    directory.push(central);
    offset += local.length + blob.size;
  }
  const directorySize = directory.reduce((sum, record) => sum + record.length, 0);
  if (offset + directorySize > MAX_OFFSET) throw new RangeError("too large for a ZIP archive");

  const end = new Uint8Array(22);
  const endView = new DataView(end.buffer);
  endView.setUint32(0, END_OF_DIRECTORY, true);
  endView.setUint16(8, files.length, true);
  endView.setUint16(10, files.length, true);
  endView.setUint32(12, directorySize, true);
  endView.setUint32(16, offset, true);
  return new Blob([...parts, ...directory, end], { type: "application/zip" });
}
