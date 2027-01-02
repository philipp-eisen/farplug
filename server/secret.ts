import { Effect } from "effect";
import { Digest, SecureRandom } from "effect/crypto";
import { Base64Url } from "effect/encoding";

/** 32 letters and digits that people do not confuse, so each random byte is fair. */
const CODE_LETTERS = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/** A name for a new row. It is not a secret. */
export const randomId = SecureRandom.SecureRandom.use((random) => random.uuidV4());

/** A secret for a link, a cookie or a program. */
export const randomSecret = SecureRandom.SecureRandom.use((random) =>
  Effect.map(random.randomBytes(32), (bytes) => Base64Url.encode(bytes)),
);

/** A secret that a person can type, with 60 bits. Use it only with a short end of life. */
export const randomCode = SecureRandom.SecureRandom.use((random) =>
  Effect.map(random.randomBytes(12), (bytes) =>
    Array.from(bytes, (byte) => CODE_LETTERS.charAt(byte % CODE_LETTERS.length)).join(""),
  ),
);

/** The database has only this, so a copy of the database opens nothing. */
export const hashSecret = (secret: string): Effect.Effect<string, never, Digest.Digest> =>
  Digest.Digest.use((digest) => digest.digestHex(Digest.sha256, new TextEncoder().encode(secret)));
