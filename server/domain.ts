import { Effect, Schema } from "effect";

export const UserId = Schema.String.pipe(Schema.brand("UserId"));
export type UserId = typeof UserId.Type;

export const TeamId = Schema.String.pipe(Schema.brand("TeamId"));
export type TeamId = typeof TeamId.Type;

export const InvitationId = Schema.String.pipe(Schema.brand("InvitationId"));
export type InvitationId = typeof InvitationId.Type;

/** The public key of a computer, which is also its address for a connection. */
export const ComputerKey = Schema.String.check(Schema.isPattern(/^[0-9a-f]{64}$/u)).pipe(
  Schema.brand("ComputerKey"),
);
export type ComputerKey = typeof ComputerKey.Type;

/** A name that a person chose. Other people see it, also in a terminal, so it is one plain line. */
export const Name = Schema.Trim.check(
  Schema.isPattern(/^[^\p{Cc}\p{Cf}\p{Zl}\p{Zp}]{1,60}$/u),
).pipe(Schema.brand("Name"));
export type Name = typeof Name.Type;

/** Only owners change a team. Each team has at least one. */
export const Role = Schema.Literals(["owner", "member"]);
export type Role = typeof Role.Type;

export const User = Schema.Struct({ id: UserId, name: Schema.String });
export type User = typeof User.Type;

export const Team = Schema.Struct({ id: TeamId, name: Schema.String });
export type Team = typeof Team.Type;

export const Member = Schema.Struct({ id: UserId, name: Schema.String, role: Role });
export type Member = typeof Member.Type;

export const Computer = Schema.Struct({
  key: ComputerKey,
  name: Schema.String,
  userId: UserId,
});
export type Computer = typeof Computer.Type;

export const Invitation = Schema.Struct({ expiresAt: Schema.Int, id: InvitationId });
export type Invitation = typeof Invitation.Type;

/** Why the server does not do what a person or a computer asked for. */
export class Refusal extends Schema.TaggedError<Refusal, { readonly brand: unique symbol }>()(
  "Refusal",
  {
    reason: Schema.Literals([
      "CodeOver",
      "InvitationOver",
      "LastOwner",
      "NoAccess",
      "SignedOut",
      "SignInFailed",
      "WrongSignature",
    ]),
  },
) {}

export const refuse = (reason: Refusal["reason"]): Effect.Effect<never, Refusal> =>
  Effect.fail(Refusal.make({ reason }));
