import { Duration, Effect, Option, Schema } from "effect";
import { HttpServerRequest, HttpServerResponse } from "effect/http";

import { refuse, type User } from "./domain.ts";
import { signInUrl } from "./github.ts";
import { randomSecret } from "./secret.ts";
import { SESSION_LASTS, signOut, userOfSession } from "./users.ts";

const SESSION = "__Host-session";
const ATTEMPT = "__Host-sign-in";
const ATTEMPT_LASTS = Duration.minutes(10);

const COOKIE = { httpOnly: true, path: "/", sameSite: "lax", secure: true } as const;

/** Only one of our pages, so a link cannot send a person to another place after the sign-in. */
const ownPage = (next: string | undefined): string =>
  next !== undefined && /^\/(?:teams|invitations)\/[\w-]+\/?$/iu.test(next) ? next : "/";

const Attempt = Schema.fromJsonString(
  Schema.Struct({ next: Schema.String, state: Schema.String, verifier: Schema.String }),
);

const url = Effect.map(
  HttpServerRequest.HttpServerRequest,
  ({ originalUrl }) => new URL(originalUrl),
);

export const origin = Effect.map(url, ({ origin: own }) => own);
export const path = Effect.map(url, ({ pathname }) => pathname);

const cookie = (
  name: string,
): Effect.Effect<string | undefined, never, HttpServerRequest.HttpServerRequest> =>
  Effect.map(HttpServerRequest.HttpServerRequest, ({ cookies }) => cookies[name]);

export const currentUser = Effect.gen(function* () {
  const secret = yield* cookie(SESSION);
  return secret === undefined ? Option.none<User>() : yield* userOfSession(secret);
});

export const startSession = (
  response: HttpServerResponse.HttpServerResponse,
  secret: string,
): Effect.Effect<HttpServerResponse.HttpServerResponse> =>
  HttpServerResponse.expireCookie(response, ATTEMPT, COOKIE).pipe(
    Effect.flatMap(
      HttpServerResponse.setCookie(SESSION, secret, { ...COOKIE, maxAge: SESSION_LASTS }),
    ),
    Effect.orDie,
  );

export const endSession = Effect.gen(function* () {
  const secret = yield* cookie(SESSION);
  if (secret !== undefined) {
    yield* signOut(secret);
  }
  return yield* HttpServerResponse.expireCookie(
    HttpServerResponse.redirect("/", { status: 303 }),
    SESSION,
    COOKIE,
  ).pipe(Effect.orDie);
});

export const callback = Effect.map(origin, (own) => `${own}/sign-in/callback`);

/** Sends the browser to GitHub. The cookie makes sure that the same browser comes back. */
export const startSignIn = Effect.fnUntraced(function* (next: string | undefined) {
  const state = yield* randomSecret;
  const verifier = yield* randomSecret;
  const attempt = yield* Effect.orDie(
    Schema.encodeEffect(Attempt)({
      next: ownPage(next),
      state,
      verifier,
    }),
  );
  const back = yield* callback;
  const location = yield* signInUrl({ callback: back, state, verifier });
  return yield* HttpServerResponse.setCookie(
    HttpServerResponse.redirect(location),
    ATTEMPT,
    attempt,
    { ...COOKIE, maxAge: ATTEMPT_LASTS },
  ).pipe(Effect.orDie);
});

/** The attempt of this browser that belongs to the answer from GitHub. */
export const finishSignIn = Effect.fnUntraced(function* (state: string) {
  const attempt = yield* cookie(ATTEMPT).pipe(
    Effect.flatMap(Schema.decodeUnknownEffect(Attempt)),
    Effect.catch(() => refuse("SignInFailed")),
  );
  return attempt.state === state ? attempt : yield* refuse("SignInFailed");
});
