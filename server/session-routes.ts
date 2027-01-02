import { Effect, Schema } from "effect";
import { HttpRouter, HttpServerRequest } from "effect/http";

import { goTo, inHtml } from "./answer.ts";
import { callback, endSession, finishSignIn, startSession, startSignIn } from "./browser.ts";
import { accountOf } from "./github.ts";
import { signIn } from "./users.ts";

const Next = Schema.Struct({ next: Schema.optionalKey(Schema.String) });

export const sessionRoutes = HttpRouter.addAll([
  HttpRouter.route(
    "GET",
    "/sign-in",
    HttpServerRequest.schemaSearchParams(Next).pipe(
      Effect.flatMap(({ next }) => startSignIn(next)),
      inHtml,
    ),
  ),
  HttpRouter.route(
    "GET",
    "/sign-in/callback",
    Effect.gen(function* () {
      const answer = yield* HttpServerRequest.schemaSearchParams(
        Schema.Struct({ code: Schema.optionalKey(Schema.String), state: Schema.String }),
      );
      // The person decided not to sign in.
      if (answer.code === undefined) {
        return goTo("/");
      }
      const { next, verifier } = yield* finishSignIn(answer.state);
      const back = yield* callback;
      const account = yield* accountOf({ callback: back, code: answer.code, verifier });
      const secret = yield* signIn(account);
      return yield* startSession(goTo(next), secret);
    }).pipe(inHtml),
  ),
  HttpRouter.route("POST", "/sign-out", endSession),
]);
