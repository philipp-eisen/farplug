import { Clock, Duration, Effect, Schema } from "effect";

import { Database, rowOr, rows } from "./database.ts";
import {
  Computer,
  Invitation,
  type InvitationId,
  Member,
  type Name,
  refuse,
  type Role,
  Team,
  TeamId,
  type UserId,
} from "./domain.ts";
import { hashSecret, randomId, randomSecret } from "./secret.ts";

const INVITATION_LASTS = Duration.days(7);

const TeamRow = Schema.Struct({ id: TeamId });
const RoleRow = Schema.Struct({ role: Member.fields.role });

/** Each change checks the rights in its own statement, so they cannot end between check and change. */
const owns = Effect.fnUntraced(function* (user: UserId, team: TeamId) {
  const sql = yield* Database;
  return sql`EXISTS (
    SELECT 1 FROM members AS actor
    WHERE actor.team_id = ${team} AND actor.user_id = ${user} AND actor.role = 'owner'
  )`;
});

const hasOtherOwner = Effect.map(
  Database,
  (sql) => sql`EXISTS (
    SELECT 1 FROM members AS other
    WHERE other.team_id = members.team_id AND other.user_id <> members.user_id
    AND other.role = 'owner'
  )`,
);

export const teamsOf = Effect.fnUntraced(function* (user: UserId) {
  const sql = yield* Database;
  return yield* rows(
    Team,
    sql`
      SELECT teams.id, teams.name FROM teams JOIN members ON members.team_id = teams.id
      WHERE members.user_id = ${user} ORDER BY teams.name, teams.id
    `,
  );
});

export const createTeam = Effect.fnUntraced(function* (user: UserId, name: Name) {
  const sql = yield* Database;
  const team = yield* Effect.map(randomId, (id) => TeamId.make(id));
  yield* sql
    .batch([
      sql`INSERT INTO teams (id, name) VALUES (${team}, ${name})`,
      sql`INSERT INTO members (team_id, user_id, role) VALUES (${team}, ${user}, 'owner')`,
    ])
    .pipe(Effect.orDie);
  return team;
});

/** What a member sees of a team. */
export const readTeam = Effect.fnUntraced(function* (user: UserId, id: TeamId) {
  const sql = yield* Database;
  const now = yield* Clock.currentTimeMillis;
  const team = yield* rowOr(
    Schema.Struct({ name: Schema.String, role: Member.fields.role }),
    sql`
      SELECT teams.name, members.role FROM teams JOIN members ON members.team_id = teams.id
      WHERE teams.id = ${id} AND members.user_id = ${user}
    `,
    refuse("NoAccess"),
  );
  const members = yield* rows(
    Member,
    sql`
      SELECT users.id, users.name, members.role
      FROM members JOIN users ON users.id = members.user_id
      WHERE members.team_id = ${id} ORDER BY users.name
    `,
  );
  const computers = yield* rows(
    Computer,
    sql`
      SELECT computers.key, computers.name, computers.user_id AS "userId"
      FROM computers JOIN members ON members.user_id = computers.user_id
      WHERE members.team_id = ${id} ORDER BY computers.name
    `,
  );
  const invitations = yield* rows(
    Invitation,
    sql`
      SELECT id, expires_at AS "expiresAt" FROM invitations
      WHERE team_id = ${id} AND expires_at > ${now} ORDER BY expires_at
    `,
  );
  return { computers, id, invitations, members, name: team.name, role: team.role };
});

export const deleteTeam = Effect.fnUntraced(function* (user: UserId, team: TeamId) {
  const sql = yield* Database;
  const isOwner = yield* owns(user, team);
  yield* rowOr(
    TeamRow,
    sql`DELETE FROM teams WHERE id = ${team} AND ${isOwner} RETURNING id`,
    refuse("NoAccess"),
  );
});

/** Finds out why a change of a member changed nothing. */
const explain = Effect.fnUntraced(function* (actor: UserId, team: TeamId, target: UserId) {
  const { members, role } = yield* readTeam(actor, team);
  const isAllowed = role === "owner" && members.some(({ id }) => id === target);
  return yield* refuse(isAllowed ? "LastOwner" : "NoAccess");
});

/** The invitations of an owner end with the role. */
export const setRole = Effect.fnUntraced(function* (
  actor: UserId,
  team: TeamId,
  change: { readonly role: Role; readonly user: UserId },
) {
  const sql = yield* Database;
  const [changed] = yield* sql
    .batch([
      sql`
        UPDATE members SET role = ${change.role}
        WHERE team_id = ${team} AND user_id = ${change.user} AND ${yield* owns(actor, team)}
        AND (${change.role} = 'owner' OR role = 'member' OR ${yield* hasOtherOwner})
        RETURNING role
      `,
      sql`
        DELETE FROM invitations WHERE team_id = ${team} AND created_by IN (
          SELECT user_id FROM members WHERE team_id = ${team} AND role = 'member'
        )
      `,
    ])
    .pipe(Effect.orDie);
  yield* rowOr(RoleRow, Effect.succeed(changed), explain(actor, team, change.user));
});

/** Owners remove members, and each member can leave. */
export const removeMember = Effect.fnUntraced(function* (
  actor: UserId,
  team: TeamId,
  target: UserId,
) {
  const sql = yield* Database;
  yield* rowOr(
    RoleRow,
    sql`
      DELETE FROM members WHERE team_id = ${team} AND user_id = ${target}
      AND (user_id = ${actor} OR ${yield* owns(actor, team)})
      AND (role = 'member' OR ${yield* hasOtherOwner})
      RETURNING role
    `,
    explain(actor, team, target),
  );
});

/** Returns the secret of the link. Only its hash stays here, so nobody can show the link again. */
export const invite = Effect.fnUntraced(function* (user: UserId, team: TeamId) {
  const sql = yield* Database;
  const now = yield* Clock.currentTimeMillis;
  const secret = yield* randomSecret;
  const secretHash = yield* hashSecret(secret);
  const id = yield* randomId;
  const expiresAt = now + Duration.toMillis(INVITATION_LASTS);
  const [, created] = yield* sql
    .batch([
      sql`DELETE FROM invitations WHERE expires_at <= ${now}`,
      sql`
        INSERT INTO invitations (id, secret_hash, team_id, created_by, expires_at)
        SELECT ${id}, ${secretHash}, ${team}, ${user}, ${expiresAt} WHERE ${yield* owns(user, team)}
        RETURNING id
      `,
    ])
    .pipe(Effect.orDie);
  return created.length === 0 ? yield* refuse("NoAccess") : secret;
});

export const cancelInvitation = Effect.fnUntraced(function* (
  user: UserId,
  team: TeamId,
  invitation: InvitationId,
) {
  const sql = yield* Database;
  yield* sql`
    DELETE FROM invitations
    WHERE id = ${invitation} AND team_id = ${team} AND ${yield* owns(user, team)}
  `.pipe(Effect.orDie);
});

/** What the person who got the link sees before the decision. */
export const readInvitation = Effect.fnUntraced(function* (user: UserId, secret: string) {
  const sql = yield* Database;
  const now = yield* Clock.currentTimeMillis;
  const secretHash = yield* hashSecret(secret);
  return yield* rowOr(
    Schema.Struct({
      inviter: Schema.String,
      isMember: Schema.BooleanFromBit,
      team: Schema.String,
      teamId: TeamId,
    }),
    sql`
      SELECT teams.id AS "teamId", teams.name AS team, users.name AS inviter, EXISTS (
        SELECT 1 FROM members WHERE team_id = teams.id AND user_id = ${user}
      ) AS "isMember"
      FROM invitations
      JOIN teams ON teams.id = invitations.team_id
      JOIN users ON users.id = invitations.created_by
      WHERE invitations.secret_hash = ${secretHash} AND invitations.expires_at > ${now}
    `,
    refuse("InvitationOver"),
  );
});

export const join = Effect.fnUntraced(function* (user: UserId, secret: string) {
  const sql = yield* Database;
  const now = yield* Clock.currentTimeMillis;
  const secretHash = yield* hashSecret(secret);
  const isThisOne = sql`secret_hash = ${secretHash} AND expires_at > ${now}`;
  const [, used] = yield* sql
    .batch([
      sql`
        INSERT INTO members (team_id, user_id, role)
        SELECT team_id, ${user}, 'member' FROM invitations WHERE ${isThisOne}
        ON CONFLICT DO NOTHING
      `,
      sql`DELETE FROM invitations WHERE ${isThisOne} RETURNING team_id AS id`,
    ])
    .pipe(Effect.orDie);
  const { id } = yield* rowOr(TeamRow, Effect.succeed(used), refuse("InvitationOver"));
  return id;
});
