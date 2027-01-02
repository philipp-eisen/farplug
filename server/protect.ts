import { Cause, Effect, Option, type Types } from "effect";
import { HttpRouter, HttpServerError, HttpServerRequest, HttpServerResponse } from "effect/http";

import { html } from "./answer.ts";
import { origin } from "./browser.ts";
import { problem, refusals } from "./pages.ts";

const HEADERS = {
  "cache-control": "no-store",
  "content-security-policy":
    "default-src 'none'; style-src 'self'; img-src data:; form-action 'self'; frame-ancestors 'none'; base-uri 'none'",
  // Not "no-referrer", because then browsers do not say which page sent a form.
  "referrer-policy": "same-origin",
  "strict-transport-security": "max-age=31536000",
  "x-content-type-options": "nosniff",
};

// The router wants to know of errors that a middleware does not handle. Here, none are left.
type Answer<R = never> = Effect.Effect<HttpServerResponse.HttpServerResponse, Types.unhandled, R>;

const notFound = html(problem("Not possible", refusals.NoAccess.text), refusals.NoAccess.status);
const broken = html(problem("Not possible", "The server has a problem. Try it again later."), 500);

const isMissing = (error: unknown): boolean =>
  HttpServerError.isHttpServerError(error) && error.reason._tag === "RouteNotFound";

/** Nothing else writes to the log, because the address of an invitation contains its secret. */
const explain = (
  cause: Cause.Cause<unknown>,
): Effect.Effect<HttpServerResponse.HttpServerResponse> =>
  cause.pipe(Cause.findErrorOption, Option.exists(isMissing))
    ? Effect.succeed(notFound)
    : Effect.logError(cause).pipe(Effect.as(broken));

/** Another web page cannot send our forms, and cannot show our pages in a frame. */
export const protect = HttpRouter.middleware(
  Effect.succeed((answer: Answer): Answer<HttpServerRequest.HttpServerRequest> =>
    Effect.gen(function* () {
      const { headers, method } = yield* HttpServerRequest.HttpServerRequest;
      const own = yield* origin;
      const isForeign =
        method !== "GET" &&
        method !== "HEAD" &&
        headers["origin"] !== undefined &&
        headers["origin"] !== own;
      const response = isForeign
        ? html(problem("Not possible", "Another web page sent this form."), 403)
        : yield* Effect.catchCause(answer, explain);
      return HttpServerResponse.setHeaders(response, HEADERS);
    }),
  ),
  { global: true },
);
