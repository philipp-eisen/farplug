import type { Computer, Invitation, Member, Refusal, Role, Team, User } from "./domain.ts";
import { html, type Markup, nothing } from "./html.ts";

const document = (title: string, user: User | undefined, content: Markup): string =>
  html`<!doctype html>
    <html lang="en">
      <head>
        <meta charset="utf-8" />
        <meta name="viewport" content="width=device-width, initial-scale=1" />
        <title>${title} · Yoinkport</title>
        <link rel="icon" href="data:," />
        <link rel="stylesheet" href="/style.css" />
      </head>
      <body>
        <header>
          <a href="/">Yoinkport</a>
          ${
            user === undefined
              ? nothing
              : html`<small>${user.name}</small>
                  <form method="post" action="/sign-out"><button>Sign out</button></form>`
          }
        </header>
        <main>
          <h1>${title}</h1>
          ${content}
        </main>
      </body>
    </html>`.text;

/** A change that nobody can undo needs a second click. */
const careful = (label: string, action: string, confirmation: string): Markup =>
  html`<details>
    <summary>${label}</summary>
    <form method="post" action="${action}"><button>${confirmation}</button></form>
  </details>`;

/** `next` is the page after the sign-in. */
export const signIn = (next: string): string =>
  document(
    "Use a USB device from another computer",
    undefined,
    html`<p>
        Connect your computers, and share the USB devices that are plugged into them with yourself
        or your team.
      </p>
      <p>
        <a class="button main" href="/sign-in?${new URLSearchParams({ next }).toString()}">
          Sign in with GitHub
        </a>
      </p>
      <small>We get your GitHub name and nothing that is private.</small>`,
  );

export const home = (
  user: User,
  computers: ReadonlyArray<Computer>,
  teams: ReadonlyArray<Team>,
): string =>
  document(
    "Your computers and teams",
    user,
    html`<h2>Computers</h2>
      ${
        computers.length === 0
          ? html`<p>You have no computers yet.</p>`
          : html`<ul>
              ${computers.map(
                ({ key, name }) =>
                  html`<li>
                    <span>${name}</span>
                    ${careful("Remove", `/computers/${key}/remove`, `Remove ${name}`)}
                  </li>`,
              )}
            </ul>`
      }
      <form method="post" action="/computers/codes">
        <button class="main">Add a computer</button>
      </form>
      <h2>Teams</h2>
      ${
        teams.length === 0
          ? html`<p>Make a team to share devices with other people.</p>`
          : html`<ul>
              ${teams.map(({ id, name }) => html`<li><a href="/teams/${id}">${name}</a></li>`)}
            </ul>`
      }
      <form method="post" action="/teams">
        <input name="name" required maxlength="60" placeholder="Name" aria-label="Team name" />
        <button>Make a team</button>
      </form>`,
  );

export const loginCode = (user: User, code: string): string =>
  document(
    "Add a computer",
    user,
    html`<p>Install Yoinkport on the computer, and run this command there:</p>
      <code>yoinkport login ${code.match(/.{4}/gu)?.join("-") ?? code}</code>
      <p>The code works once, for 10 minutes. Do not give it to another person.</p>
      <p><a href="/">Done</a></p>`,
  );

interface TeamView extends Team {
  readonly computers: ReadonlyArray<Computer>;
  readonly invitations: ReadonlyArray<Invitation>;
  readonly members: ReadonlyArray<Member>;
  readonly role: Role;
}

const memberItem = (user: User, team: TeamView, member: Member): Markup => {
  const path = `/teams/${team.id}/members/${member.id}`;
  const names = team.computers.filter(({ userId }) => userId === member.id).map(({ name }) => name);
  const otherRole = member.role === "owner" ? "member" : "owner";
  return html`<li>
    <span>${member.name}</span>
    <small>${names.length === 0 ? "No computers" : names.join(", ")}</small>
    <small>${member.role === "owner" ? "Owner" : "Member"}</small>
    ${
      team.role === "owner"
        ? html`<form method="post" action="${path}/role">
            <button name="role" value="${otherRole}">Make ${otherRole}</button>
          </form>`
        : nothing
    }
    ${member.id === user.id ? careful("Leave", `${path}/remove`, `Leave ${team.name}`) : nothing}
    ${
      member.id !== user.id && team.role === "owner"
        ? careful("Remove", `${path}/remove`, `Remove ${member.name}`)
        : nothing
    }
  </li>`;
};

const daysLeft = (expiresAt: number, now: number): string => {
  const days = Math.ceil((expiresAt - now) / 86_400_000);
  return days === 1 ? "1 day left" : `${days} days left`;
};

const ownerPart = (team: TeamView, now: number): Markup =>
  html`<h2>Invitations</h2>
    ${
      team.invitations.length === 0
        ? html`<p>No invitation is open.</p>`
        : html`<ul>
            ${team.invitations.map(
              ({ expiresAt, id }) =>
                html`<li>
                  <span>Invitation link</span>
                  <small>${daysLeft(expiresAt, now)}</small>
                  <form method="post" action="/teams/${team.id}/invitations/${id}/cancel">
                    <button>Cancel</button>
                  </form>
                </li>`,
            )}
          </ul>`
    }
    <form method="post" action="/teams/${team.id}/invitations">
      <button class="main">Invite a person</button>
    </form>
    ${careful("Delete the team", `/teams/${team.id}/delete`, `Delete ${team.name}`)}`;

export const team = (user: User, view: TeamView, now: number): string =>
  document(
    view.name,
    user,
    html`<h2>Members</h2>
      <ul>
        ${view.members.map((member) => memberItem(user, view, member))}
      </ul>
      ${view.role === "owner" ? ownerPart(view, now) : nothing}`,
  );

export const invitationLink = (user: User, teamPath: string, link: string): string =>
  document(
    "Invite a person",
    user,
    html`<p>Send this link to the person. It works once, for 7 days.</p>
      <code>${link}</code>
      <p>We do not show the link again. Everyone who has it can join.</p>
      <p><a href="${teamPath}">Done</a></p>`,
  );

export const invitation = (
  user: User,
  path: string,
  view: {
    readonly inviter: string;
    readonly isMember: boolean;
    readonly team: string;
    readonly teamId: string;
  },
): string =>
  document(
    `Join ${view.team}`,
    user,
    view.isMember
      ? html`<p>You are already a member.</p>
          <p><a href="/teams/${view.teamId}">Open the team</a></p>`
      : html`<p>${view.inviter} invites you.</p>
          <p>
            The members see your name and the names of your computers. They can use only the devices
            that you share with them.
          </p>
          <form method="post" action="${path}"><button class="main">Join</button></form>`,
  );

/** One text for each reason, for people in the browser and in the terminal. */
export const refusals: Readonly<
  Record<Refusal["reason"], { readonly status: number; readonly text: string }>
> = {
  CodeOver: {
    status: 410,
    text: "This code is wrong, too old or already used. Make a new one on the web page.",
  },
  InvitationOver: {
    status: 410,
    text: "This invitation is too old, cancelled or already used. Ask for a new one.",
  },
  LastOwner: { status: 409, text: "A team needs an owner. Make another member owner first." },
  NoAccess: { status: 404, text: "This page does not exist, or you cannot use it." },
  SignInFailed: { status: 502, text: "The sign-in with GitHub did not work. Try it again." },
  SignedOut: { status: 401, text: "This computer is not signed in. Run yoinkport login." },
  WrongSignature: { status: 403, text: "The signature of this computer is not correct." },
};

export const problem = (title: string, text: string): string =>
  document(
    title,
    undefined,
    html`<p>${text}</p>
      <p><a href="/">Continue</a></p>`,
  );
