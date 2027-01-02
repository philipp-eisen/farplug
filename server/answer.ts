import { Effect, Option, type Schema } from "effect";
import { type HttpServerError, HttpServerRequest, HttpServerResponse } from "effect/http";

import { currentUser, path } from "./browser.ts";
import type { Refusal, User } from "./domain.ts";
import { problem, refusals, signIn } from "./pages.ts";

type Response = HttpServerResponse.HttpServerResponse;
type Failure = HttpServerError.HttpServerError | Refusal | Schema.SchemaError;

const WRONG_INPUT = "The input is not correct. Go back and try it again.";

export const html = (body: string, status = 200): Response =>
  HttpServerResponse.text(body, { contentType: "text/html; charset=utf-8", status });

/** After a form, so that a reload does not send the form again. */
export const goTo = (location: string): Response =>
  HttpServerResponse.redirect(location, { status: 303 });

export const inHtml = <R>(
  answer: Effect.Effect<Response, Failure, R>,
): Effect.Effect<Response, never, R> =>
  Effect.catchTags(answer, {
    HttpServerError: () => Effect.succeed(html(problem("Not possible", WRONG_INPUT), 400)),
    Refusal: ({ reason }) =>
      Effect.succeed(html(problem("Not possible", refusals[reason].text), refusals[reason].status)),
    SchemaError: () => Effect.succeed(html(problem("Not possible", WRONG_INPUT), 400)),
  });

export const json = (body: unknown, status = 200): Response =>
  HttpServerResponse.jsonUnsafe(body, { status });

export const inJson = <R>(
  answer: Effect.Effect<Response, Failure, R>,
): Effect.Effect<Response, never, R> =>
  Effect.catchTags(answer, {
    HttpServerError: () => Effect.succeed(json({ error: "BadRequest", text: WRONG_INPUT }, 400)),
    Refusal: ({ reason }) =>
      Effect.succeed(json({ error: reason, text: refusals[reason].text }, refusals[reason].status)),
    SchemaError: () => Effect.succeed(json({ error: "BadRequest", text: WRONG_INPUT }, 400)),
  });

type SessionNeeds = Effect.Services<typeof currentUser>;

/** For a page or a form that only a signed-in person can use. */
export const signedIn = <R>(
  handle: (user: User) => Effect.Effect<Response, Failure, R>,
): Effect.Effect<Response, never, R | SessionNeeds> =>
  Effect.gen(function* () {
    const user = yield* currentUser;
    if (Option.isSome(user)) {
      return yield* handle(user.value);
    }
    const { method } = yield* HttpServerRequest.HttpServerRequest;
    const next = yield* path;
    return method === "POST" ? goTo("/") : html(signIn(next));
  }).pipe(inHtml);
