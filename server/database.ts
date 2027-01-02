import { D1Client } from "@effect/sql-d1";
import { Effect, Option, Schema } from "effect";
import type { SqlError } from "effect/sql";

/** Our own statements and tables are correct, so a failure is a defect and not an answer. */
export const rows = <A, I>(
  schema: Schema.Codec<A, I>,
  statement: Effect.Effect<ReadonlyArray<unknown>, SqlError.SqlError>,
): Effect.Effect<ReadonlyArray<A>> =>
  statement.pipe(Effect.flatMap(Schema.decodeUnknownEffect(Schema.Array(schema))), Effect.orDie);

export const row = <A, I>(
  schema: Schema.Codec<A, I>,
  statement: Effect.Effect<ReadonlyArray<unknown>, SqlError.SqlError>,
): Effect.Effect<Option.Option<A>> =>
  Effect.map(rows(schema, statement), ([first]) => Option.fromUndefinedOr(first));

/** For a statement that gives no row when the person or computer cannot do what it asks for. */
export const rowOr = <A, I, E, R>(
  schema: Schema.Codec<A, I>,
  statement: Effect.Effect<ReadonlyArray<unknown>, SqlError.SqlError>,
  otherwise: Effect.Effect<never, E, R>,
): Effect.Effect<A, E, R> =>
  Effect.flatMap(
    row(schema, statement),
    Option.match({ onNone: () => otherwise, onSome: (found) => Effect.succeed(found) }),
  );

export const Database = D1Client.D1Client;
