import { Effect, Schema } from "effect";
import { HttpRouter } from "effect/http";

import { goTo, html, signedIn } from "./answer.ts";
import { computersOf, createLoginCode, removeComputer } from "./computers.ts";
import { ComputerKey } from "./domain.ts";
import { home, loginCode } from "./pages.ts";
import { teamsOf } from "./teams.ts";

export const homeRoutes = HttpRouter.addAll([
  HttpRouter.route(
    "GET",
    "/",
    signedIn((user) =>
      Effect.zipWith(computersOf(user.id), teamsOf(user.id), (ownComputers, ownTeams) =>
        html(home(user, ownComputers, ownTeams)),
      ),
    ),
  ),
  HttpRouter.route(
    "POST",
    "/computers/codes",
    signedIn((user) => Effect.map(createLoginCode(user.id), (code) => html(loginCode(user, code)))),
  ),
  HttpRouter.route(
    "POST",
    "/computers/:key/remove",
    signedIn((user) =>
      Effect.gen(function* () {
        const { key } = yield* HttpRouter.schemaPathParams(Schema.Struct({ key: ComputerKey }));
        yield* removeComputer(user.id, key);
        return goTo("/");
      }),
    ),
  ),
]);
