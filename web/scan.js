// Reads a QR code from a photo. A live camera view would be nicer, but
// browsers grant camera access to HTTPS pages only, and the server has to
// work over plain HTTP in the LAN; taking a photo through a file input does.

const DECODER_URL = "/assets/vendor/jsQR.js";
/**
 * Longest image side per attempt, in pixels. A phone photo has far more
 * pixels than the decoder needs, and it finds some codes only at another size.
 */
const ATTEMPT_SIZES = [1024, 1600, 640];

let decoder = null;

/** Loaded on first use: only a phone that scans needs the decoder. */
function loadDecoder() {
  decoder ??= new Promise((resolve, reject) => {
    const script = document.createElement("script");
    script.src = DECODER_URL;
    script.onload = () => resolve(window.jsQR);
    script.onerror = () => {
      decoder = null;
      reject(new Error("QR decoder could not be loaded"));
    };
    document.head.append(script);
  });
  return decoder;
}

function loadImage(file) {
  return new Promise((resolve, reject) => {
    const url = URL.createObjectURL(file);
    const image = new Image();
    const settle = (finish, value) => {
      URL.revokeObjectURL(url);
      finish(value);
    };
    image.onload = () => settle(resolve, image);
    image.onerror = () => settle(reject, new Error("photo could not be read"));
    image.src = url;
  });
}

/** The text of the QR code in the photo, or null if none is found. */
export async function readQrCode(file) {
  const [decode, image] = await Promise.all([loadDecoder(), loadImage(file)]);
  const longest = Math.max(image.naturalWidth, image.naturalHeight);
  const canvas = document.createElement("canvas");
  const context = canvas.getContext("2d", { willReadFrequently: true });
  const tried = new Set();
  for (const size of ATTEMPT_SIZES) {
    const scale = Math.min(1, size / longest);
    if (tried.has(scale)) continue;
    tried.add(scale);
    canvas.width = Math.max(1, Math.round(image.naturalWidth * scale));
    canvas.height = Math.max(1, Math.round(image.naturalHeight * scale));
    context.drawImage(image, 0, 0, canvas.width, canvas.height);
    const pixels = context.getImageData(0, 0, canvas.width, canvas.height);
    const found = decode(pixels.data, pixels.width, pixels.height);
    if (found?.data) return found.data;
  }
  return null;
}
