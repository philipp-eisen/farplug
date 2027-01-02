import { Effect } from "effect";
import { HttpRouter, HttpServerRequest, HttpServerResponse } from "effect/http";

import { html } from "./answer.ts";
import { origin } from "./browser.ts";
import { problem } from "./pages.ts";

/** Another web page cannot send our forms, and cannot show our pages in a frame. */
export const protect = HttpRouter.middleware(
  Effect.succeed((answer) =>
    Effect.gen(function* () {
      const request = yield* HttpServerRequest.HttpServerRequest;
      const { origin: sender } = request.headers;
      const isForeign =
        request.method !== "GET" &&
        request.method !== "HEAD" &&
        sender !== undefined &&
        sender !== (yield* origin);
      const response = isForeign
        ? html(problem("Not possible", "Another web page sent this form."), 403)
        : yield* answer;
      return HttpServerResponse.setHeaders(response, {
        "cache-control": "no-store",
        "content-security-policy":
          "default-src 'none'; style-src 'self'; img-src data:; form-action 'self'; frame-ancestors 'none'; base-uri 'none'",
        // Not "no-referrer", because then browsers do not say which page sent a form.
        "referrer-policy": "same-origin",
        "strict-transport-security": "max-age=31536000",
        "x-content-type-options": "nosniff",
      });
    }),
  ),
  { global: true },
);
