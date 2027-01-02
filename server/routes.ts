import { Effect, Layer } from "effect";
import { HttpRouter, HttpServerResponse } from "effect/http";

import { inHtml } from "./answer.ts";
import { api } from "./api.ts";
import { refuse } from "./domain.ts";
import { homeRoutes } from "./home-routes.ts";
import { protect } from "./protect.ts";
import { sessionRoutes } from "./session-routes.ts";
import { style } from "./style.ts";
import { teamRoutes } from "./team-routes.ts";

const rest = HttpRouter.addAll([
  HttpRouter.route(
    "GET",
    "/style.css",
    Effect.succeed(HttpServerResponse.text(style, { contentType: "text/css; charset=utf-8" })),
  ),
  HttpRouter.route("*", "*", refuse("NoAccess").pipe(inHtml)),
]);

export const routes = Layer.mergeAll(homeRoutes, sessionRoutes, teamRoutes, api, rest, protect);
