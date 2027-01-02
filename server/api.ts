import { Effect } from "effect";
import { HttpRouter, HttpServerRequest } from "effect/http";

import { inJson, json } from "./answer.ts";
import { Login, logIn, logOut, readDirectory } from "./computers.ts";

const token = Effect.map(
  HttpServerRequest.HttpServerRequest,
  ({ headers }) => headers["authorization"]?.replace(/^Bearer /u, "") ?? "",
);

/** For the program on a computer. */
export const api = HttpRouter.addAll([
  HttpRouter.route(
    "POST",
    "/api/login",
    Effect.gen(function* () {
      const login = yield* HttpServerRequest.schemaBodyJson(Login);
      const secret = yield* logIn(login);
      return json({ token: secret });
    }).pipe(inJson),
  ),
  HttpRouter.route(
    "POST",
    "/api/logout",
    Effect.gen(function* () {
      const secret = yield* token;
      yield* logOut(secret);
      return json({});
    }),
  ),
  HttpRouter.route(
    "GET",
    "/api/directory",
    Effect.gen(function* () {
      const secret = yield* token;
      const directory = yield* readDirectory(secret);
      return json(directory);
    }).pipe(inJson),
  ),
]);
