import { Clock, Effect, Layer, Schema } from "effect";
import { HttpRouter, HttpServerRequest } from "effect/http";

import { goTo, html, signedIn } from "./answer.ts";
import { origin } from "./browser.ts";
import { InvitationId, Name, Role, TeamId, UserId } from "./domain.ts";
import { invitation, invitationLink, team as teamPage } from "./pages.ts";
import {
  cancelInvitation,
  createTeam,
  deleteTeam,
  invite,
  join,
  readInvitation,
  readTeam,
  removeMember,
  setRole,
} from "./teams.ts";

const TeamPath = HttpRouter.schemaPathParams(Schema.Struct({ team: TeamId }));
const MemberPath = HttpRouter.schemaPathParams(Schema.Struct({ team: TeamId, user: UserId }));
const SecretPath = HttpRouter.schemaPathParams(Schema.Struct({ secret: Schema.String }));

const teams = HttpRouter.addAll([
  HttpRouter.route(
    "POST",
    "/teams",
    signedIn((user) =>
      Effect.gen(function* () {
        const { name } = yield* HttpServerRequest.schemaBodyUrlParams(
          Schema.Struct({ name: Name }),
        );
        const team = yield* createTeam(user.id, name);
        return goTo(`/teams/${team}`);
      }),
    ),
  ),
  HttpRouter.route(
    "GET",
    "/teams/:team",
    signedIn((user) =>
      Effect.gen(function* () {
        const { team } = yield* TeamPath;
        const view = yield* readTeam(user.id, team);
        const now = yield* Clock.currentTimeMillis;
        return html(teamPage(user, view, now));
      }),
    ),
  ),
  HttpRouter.route(
    "POST",
    "/teams/:team/delete",
    signedIn((user) =>
      Effect.gen(function* () {
        const { team } = yield* TeamPath;
        yield* deleteTeam(user.id, team);
        return goTo("/");
      }),
    ),
  ),
  HttpRouter.route(
    "POST",
    "/teams/:team/members/:user/role",
    signedIn((user) =>
      Effect.gen(function* () {
        const { team, user: member } = yield* MemberPath;
        const { role } = yield* HttpServerRequest.schemaBodyUrlParams(
          Schema.Struct({ role: Role }),
        );
        yield* setRole(user.id, team, { role, user: member });
        return goTo(`/teams/${team}`);
      }),
    ),
  ),
  HttpRouter.route(
    "POST",
    "/teams/:team/members/:user/remove",
    signedIn((user) =>
      Effect.gen(function* () {
        const { team, user: member } = yield* MemberPath;
        yield* removeMember(user.id, team, member);
        return goTo(member === user.id ? "/" : `/teams/${team}`);
      }),
    ),
  ),
]);

const invitations = HttpRouter.addAll([
  HttpRouter.route(
    "POST",
    "/teams/:team/invitations",
    signedIn((user) =>
      Effect.gen(function* () {
        const { team } = yield* TeamPath;
        const secret = yield* invite(user.id, team);
        const own = yield* origin;
        return html(invitationLink(user, `/teams/${team}`, `${own}/invitations/${secret}`));
      }),
    ),
  ),
  HttpRouter.route(
    "POST",
    "/teams/:team/invitations/:invitation/cancel",
    signedIn((user) =>
      Effect.gen(function* () {
        const params = yield* HttpRouter.schemaPathParams(
          Schema.Struct({ invitation: InvitationId, team: TeamId }),
        );
        yield* cancelInvitation(user.id, params.team, params.invitation);
        return goTo(`/teams/${params.team}`);
      }),
    ),
  ),
  HttpRouter.route(
    "GET",
    "/invitations/:secret",
    signedIn((user) =>
      Effect.gen(function* () {
        const { secret } = yield* SecretPath;
        const view = yield* readInvitation(user.id, secret);
        return html(invitation(user, `/invitations/${secret}`, view));
      }),
    ),
  ),
  HttpRouter.route(
    "POST",
    "/invitations/:secret",
    signedIn((user) =>
      Effect.gen(function* () {
        const { secret } = yield* SecretPath;
        const team = yield* join(user.id, secret);
        return goTo(`/teams/${team}`);
      }),
    ),
  ),
]);

export const teamRoutes = Layer.merge(teams, invitations);
