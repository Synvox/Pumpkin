/**
 * HMAC-SHA256 over raw webhook bytes. Uses node:crypto when present (the
 * local director process) and Web Crypto otherwise (Sails QuickJS).
 */

function asBytes(body) {
  if (body instanceof Uint8Array) {
    return body;
  }
  if (typeof Buffer !== "undefined" && Buffer.isBuffer(body)) {
    return body;
  }
  if (typeof body === "string") {
    return new TextEncoder().encode(body);
  }
  return new Uint8Array(body);
}

function toHex(bytes) {
  let out = "";
  for (const b of bytes) {
    out += b.toString(16).padStart(2, "0");
  }
  return out;
}

let cachedNode = undefined;

async function loadNodeCrypto() {
  if (cachedNode !== undefined) {
    return cachedNode;
  }
  try {
    cachedNode = await import("node:crypto");
  } catch {
    cachedNode = null;
  }
  return cachedNode;
}

/** Constant-time hex compare. Different lengths return false without throwing. */
export function timingSafeEqualHex(a, b) {
  const left = String(a ?? "").toLowerCase();
  const right = String(b ?? "").toLowerCase();
  if (left.length !== right.length || left.length === 0) {
    return false;
  }
  let diff = 0;
  for (let i = 0; i < left.length; i += 1) {
    diff |= left.charCodeAt(i) ^ right.charCodeAt(i);
  }
  return diff === 0;
}

export async function hmacSha256Hex(secret, body) {
  const bytes = asBytes(body);
  const node = await loadNodeCrypto();
  if (node?.createHmac) {
    return node.createHmac("sha256", secret).update(bytes).digest("hex");
  }
  const subtle = globalThis.crypto?.subtle;
  if (!subtle) {
    throw new Error("no HMAC implementation (need node:crypto or Web Crypto)");
  }
  const key = await subtle.importKey(
    "raw",
    new TextEncoder().encode(secret),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  const sig = await subtle.sign("HMAC", key, bytes);
  return toHex(new Uint8Array(sig));
}

export async function signatureHeader(secret, body) {
  return `sha256=${await hmacSha256Hex(secret, body)}`;
}

/**
 * Constant-time check of `X-Kingdoms-Signature` against the raw body.
 * Accepts `sha256=` and `SHA256=` prefixes, matching the server.
 */
export async function verifySignature(secret, body, header) {
  if (!secret || header == null) {
    return false;
  }
  const got = String(header)
    .trim()
    .replace(/^sha256=/i, "")
    .trim();
  if (!got) {
    return false;
  }
  const want = await hmacSha256Hex(secret, body);
  return timingSafeEqualHex(got, want);
}

export { asBytes };
