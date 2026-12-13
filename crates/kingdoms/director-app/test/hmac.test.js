import { test } from "node:test";
import assert from "node:assert/strict";
import { createHmac } from "node:crypto";
import {
  hmacSha256Hex,
  signatureHeader,
  verifySignature,
  timingSafeEqualHex,
} from "../src/hmac.js";

const BODY = '{"event":"raid_started","tick":12}';

test("hmac matches node:crypto for known bytes", async () => {
  const secret = "webhook-secret";
  const got = await hmacSha256Hex(secret, BODY);
  const want = createHmac("sha256", secret).update(BODY).digest("hex");
  assert.equal(got, want);
  assert.equal(got.length, 64);
  assert.notEqual(await hmacSha256Hex("other", BODY), got);
});

test("RFC 4232 HMAC-SHA256 test case 2", async () => {
  const hex = await hmacSha256Hex("Jefe", "what do ya want for nothing?");
  assert.equal(
    hex,
    "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
  );
});

test("signature header verifies and rejects tampering", async () => {
  const secret = "webhook-secret";
  const header = await signatureHeader(secret, BODY);
  assert.match(header, /^sha256=[0-9a-f]{64}$/);
  assert.equal(await verifySignature(secret, BODY, header), true);
  assert.equal(
    await verifySignature(secret, BODY, header.replace("sha256=", "SHA256=")),
    true,
  );
  assert.equal(await verifySignature(secret, BODY, "sha256=deadbeef"), false);
  assert.equal(await verifySignature("other", BODY, header), false);
  assert.equal(
    await verifySignature(secret, '{"event":"town_captured"}', header),
    false,
  );
  assert.equal(await verifySignature(secret, BODY, ""), false);
  assert.equal(await verifySignature(secret, BODY, null), false);
});

test("timing-safe hex compare rejects length mismatch", () => {
  assert.equal(timingSafeEqualHex("aa", "aa"), true);
  assert.equal(timingSafeEqualHex("AA", "aa"), true);
  assert.equal(timingSafeEqualHex("aa", "ab"), false);
  assert.equal(timingSafeEqualHex("aa", "aabb"), false);
  assert.equal(timingSafeEqualHex("", ""), false);
});
