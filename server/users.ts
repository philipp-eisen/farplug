import { Clock, Duration, Effect } from "effect";

import { Database, row } from "./database.ts";
import { User } from "./domain.ts";
import { hashSecret, randomId, randomSecret } from "./secret.ts";

export const SESSION_LASTS = Duration.days(30);

/** Starts a session for the person who has this GitHub account, and makes the user if necessary. */
export const signIn = Effect.fnUntraced(function* (account: {
  readonly id: number;
  readonly login: string;
}) {
  const sql = yield* Database;
  const now = yield* Clock.currentTimeMillis;
  const secret = yield* randomSecret;
  const secretHash = yield* hashSecret(secret);
  const newId = yield* randomId;
  yield* sql
    .batch([
      sql`
        INSERT INTO users (id, github_id, name) VALUES (${newId}, ${account.id}, ${account.login})
        ON CONFLICT (github_id) DO UPDATE SET name = excluded.name
      `,
      sql`DELETE FROM sessions WHERE expires_at <= ${now}`,
      sql`
        INSERT INTO sessions (secret_hash, user_id, expires_at)
        SELECT ${secretHash}, id, ${now + Duration.toMillis(SESSION_LASTS)}
        FROM users WHERE github_id = ${account.id}
      `,
    ])
    .pipe(Effect.orDie);
  return secret;
});

export const signOut = Effect.fnUntraced(function* (secret: string) {
  const sql = yield* Database;
  const secretHash = yield* hashSecret(secret);
  yield* sql`DELETE FROM sessions WHERE secret_hash = ${secretHash}`.pipe(Effect.orDie);
});

export const userOfSession = Effect.fnUntraced(function* (secret: string) {
  const sql = yield* Database;
  const now = yield* Clock.currentTimeMillis;
  const secretHash = yield* hashSecret(secret);
  return yield* row(
    User,
    sql`
      SELECT users.id, users.name FROM sessions JOIN users ON users.id = sessions.user_id
      WHERE sessions.secret_hash = ${secretHash} AND sessions.expires_at > ${now}
    `,
  );
});
