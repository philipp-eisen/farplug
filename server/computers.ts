import { Clock, Duration, Effect, Schema } from "effect";
import { Signature } from "effect/crypto";

import { Database, rowOr, rows } from "./database.ts";
import { Computer, ComputerKey, Name, refuse, Team, TeamId, User, UserId } from "./domain.ts";
import { hashSecret, randomCode, randomSecret } from "./secret.ts";

const CODE_LASTS = Duration.minutes(10);

export const computersOf = Effect.fnUntraced(function* (user: UserId) {
  const sql = yield* Database;
  return yield* rows(
    Computer,
    sql`
      SELECT key, name, user_id AS "userId" FROM computers
      WHERE user_id = ${user} ORDER BY name, key
    `,
  );
});

/** A code that adds one computer to the user who asked for it. */
export const createLoginCode = Effect.fnUntraced(function* (user: UserId) {
  const sql = yield* Database;
  const now = yield* Clock.currentTimeMillis;
  const code = yield* randomCode;
  const secretHash = yield* hashSecret(code);
  yield* sql
    .batch([
      sql`DELETE FROM login_codes WHERE expires_at <= ${now}`,
      sql`
        INSERT INTO login_codes (secret_hash, user_id, expires_at)
        VALUES (${secretHash}, ${user}, ${now + Duration.toMillis(CODE_LASTS)})
      `,
    ])
    .pipe(Effect.orDie);
  return code;
});

export const Login = Schema.Struct({
  /** As the page shows it, or without the spaces and lines between the groups. */
  code: Schema.String,
  key: ComputerKey,
  name: Name,
  /** Shows that the computer has the private key. It is over `yoinkport login ` and the code. */
  signature: Schema.Uint8ArrayFromHex,
});

const signedText = (code: string): Uint8Array =>
  new TextEncoder().encode(`yoinkport login ${code}`);

/**
 * Adds a computer. It gets the secret with which it asks for its directory, and the name of its
 * user, so that the person sees when the code was from somebody else.
 */
export const logIn = Effect.fnUntraced(function* (login: typeof Login.Type) {
  const sql = yield* Database;
  const signature = yield* Signature.Signature;
  const now = yield* Clock.currentTimeMillis;
  const code = login.code.toUpperCase().replaceAll(/[^A-Z0-9]/gu, "");
  const isSigned = yield* Signature.publicKey(
    Signature.ed25519,
    Uint8Array.fromHex(login.key),
  ).pipe(
    Effect.flatMap((key) => signature.verify(key, login.signature, signedText(code))),
    Effect.orElseSucceed(() => false),
  );
  if (!isSigned) {
    return yield* refuse("WrongSignature");
  }
  const codeHash = yield* hashSecret(code);
  const token = yield* randomSecret;
  const tokenHash = yield* hashSecret(token);
  // The key proves which computer this is, so it can also move to another user.
  const isOpen = sql`secret_hash = ${codeHash} AND expires_at > ${now}`;
  const [users] = yield* sql
    .batch([
      sql`
        SELECT users.id, users.name FROM login_codes JOIN users ON users.id = login_codes.user_id
        WHERE ${isOpen}
      `,
      sql`
        INSERT INTO computers (key, user_id, name, token_hash)
        SELECT ${login.key}, user_id, ${login.name}, ${tokenHash} FROM login_codes
        WHERE ${isOpen}
        ON CONFLICT (key) DO UPDATE SET
          user_id = excluded.user_id, name = excluded.name, token_hash = excluded.token_hash
      `,
      sql`DELETE FROM login_codes WHERE secret_hash = ${codeHash}`,
    ])
    .pipe(Effect.orDie);
  const user = yield* rowOr(User, Effect.succeed(users), refuse("CodeOver"));
  return { token, user: user.name };
});

export const removeComputer = Effect.fnUntraced(function* (user: UserId, key: ComputerKey) {
  const sql = yield* Database;
  yield* rowOr(
    Schema.Struct({ key: ComputerKey }),
    sql`DELETE FROM computers WHERE key = ${key} AND user_id = ${user} RETURNING key`,
    refuse("NoAccess"),
  );
});

export const logOut = Effect.fnUntraced(function* (token: string) {
  const sql = yield* Database;
  const tokenHash = yield* hashSecret(token);
  yield* sql`DELETE FROM computers WHERE token_hash = ${tokenHash}`.pipe(Effect.orDie);
});

const Membership = Schema.Struct({ teamId: TeamId, userId: UserId });

/** The people and computers that the user of a computer can share devices with. */
export const readDirectory = Effect.fnUntraced(function* (token: string) {
  const sql = yield* Database;
  const tokenHash = yield* hashSecret(token);
  const { userId } = yield* rowOr(
    Schema.Struct({ userId: UserId }),
    sql`SELECT user_id AS "userId" FROM computers WHERE token_hash = ${tokenHash}`,
    refuse("SignedOut"),
  );
  const ownTeams = sql`SELECT team_id FROM members WHERE user_id = ${userId}`;
  const visible = sql`
    SELECT ${userId} UNION SELECT user_id FROM members WHERE team_id IN (${ownTeams})
  `;
  // One batch, so all lists are from the same moment.
  const [teams, members, users, computers] = yield* sql
    .batch([
      sql`SELECT id, name FROM teams WHERE id IN (${ownTeams}) ORDER BY name, id`,
      sql`
        SELECT team_id AS "teamId", user_id AS "userId" FROM members
        WHERE team_id IN (${ownTeams}) ORDER BY team_id, user_id
      `,
      sql`SELECT id, name FROM users WHERE id IN (${visible}) ORDER BY name`,
      sql`
        SELECT key, name, user_id AS "userId" FROM computers
        WHERE user_id IN (${visible}) ORDER BY name, key
      `,
    ])
    .pipe(Effect.orDie);
  return {
    computers: yield* rows(Computer, Effect.succeed(computers)),
    members: yield* rows(Membership, Effect.succeed(members)),
    teams: yield* rows(Team, Effect.succeed(teams)),
    userId,
    users: yield* rows(User, Effect.succeed(users)),
  };
});
