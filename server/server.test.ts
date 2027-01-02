import { execFile } from "node:child_process";
import { generateKeyPairSync, sign } from "node:crypto";
import { mkdtemp, readFile, rm, stat } from "node:fs/promises";
import { tmpdir } from "node:os";

import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from "@effect/vitest";
import { blake3 } from "@noble/hashes/blake3.js";
import type { Effect } from "effect";
import { convertV4MiniflareOptions, Miniflare } from "miniflare";

import type { readDirectory } from "./computers.ts";
import type { Relay } from "./relay.ts";

type Directory = Effect.Success<ReturnType<typeof readDirectory>>;

/** The accounts of a GitHub that answers each code with the account that has this login. */
const ACCOUNTS: Readonly<Record<string, number>> = { ada: 1, bob: 2, eve: 3 };

const github = async (request: { url: string; headers: Headers; text: () => Promise<string> }) => {
  const url = new URL(request.url);
  if (url.href === "https://github.com/login/oauth/access_token") {
    const form = new URLSearchParams(await request.text());
    const login = form.get("code") ?? "";
    const isOurs = form.get("client_secret") === "hidden" && form.get("code_verifier") !== null;
    return Response.json(
      isOurs && login in ACCOUNTS ? { access_token: login } : { error: "bad_verification_code" },
    );
  }
  if (url.href === "https://api.github.com/user" && request.headers.has("user-agent")) {
    const login = request.headers.get("authorization")?.replace("Bearer ", "") ?? "";
    return Response.json({ id: ACCOUNTS[login], login });
  }
  return new Response("unexpected request", { status: 500 });
};

const logged: Array<string> = [];

const server = new Miniflare(
  convertV4MiniflareOptions({
    bindings: { GITHUB_CLIENT_ID: "yoinkport", GITHUB_CLIENT_SECRET: "hidden" },
    compatibilityDate: "2026-12-16",
    d1Databases: ["DB"],
    durableObjects: { RELAY: { className: "Relay", useSQLite: true } },
    handleStructuredLogs: ({ message }) => {
      logged.push(message);
    },
    modules: true,
    outboundService: github as never,
    scriptPath: "dist/server/worker.js",
  }),
);

const { origin } = await server.ready;

const sql = async (statement: string) => {
  const database = await server.getD1Database("DB");
  return database.prepare(statement).run();
};

beforeAll(async () => {
  const tables = await readFile("server/migrations/0001_start.sql", "utf8");
  for (const statement of tables.replaceAll(/^--.*$/gmu, "").split(";")) {
    if (statement.trim() !== "") {
      await sql(statement);
    }
  }
});

afterAll(() => server.dispose());

beforeEach(async () => {
  await sql("DELETE FROM teams");
  await sql("DELETE FROM users");
});

const request = (path: string, init: RequestInit = {}) =>
  fetch(new URL(path, origin), { ...init, redirect: "manual" });

/** A browser with cookies. It follows a redirect after a form. */
class Browser {
  readonly #cookies = new Map<string, string>();

  async open(
    path: string,
    init: { body?: URLSearchParams; headers?: Record<string, string>; method?: string } = {},
  ) {
    const cookie = [...this.#cookies].map(([name, value]) => `${name}=${value}`).join("; ");
    const response = await request(path, { ...init, headers: { cookie, ...init.headers } });
    for (const line of response.headers.getSetCookie()) {
      const [pair = ""] = line.split(";");
      const [name = "", value = ""] = pair.split("=");
      this.#cookies.delete(name);
      if (value !== "") {
        this.#cookies.set(name, value);
      }
    }
    return {
      location: response.headers.get("location"),
      status: response.status,
      text: await response.text(),
    };
  }

  async send(path: string, form: Record<string, string> = {}, sender = origin) {
    const answer = await this.open(path, {
      body: new URLSearchParams(form),
      headers: { origin: sender },
      method: "POST",
    });
    return answer.status === 303 ? this.open(answer.location ?? "") : answer;
  }

  async signIn(login: string, next = "/") {
    const start = await this.open(`/sign-in?${new URLSearchParams({ next }).toString()}`);
    const { state } = Object.fromEntries(new URL(start.location ?? "").searchParams);
    return this.open(`/sign-in/callback?code=${login}&state=${state}`);
  }
}

const signedIn = async (login: string) => {
  const browser = new Browser();
  await browser.signIn(login);
  return browser;
};

const find = (pattern: RegExp, text: string): string => {
  const found = pattern.exec(text)?.groups?.["found"];
  if (found === undefined) {
    throw new Error(`no ${pattern.source} in ${text}`);
  }
  return found;
};

const createTeam = async (owner: Browser, name = "Lab") => {
  const { location } = await owner.open("/teams", {
    body: new URLSearchParams({ name }),
    method: "POST",
  });
  return location ?? "";
};

const invite = async (owner: Browser, team: string) =>
  find(
    /<code>http:\/\/[^/]*(?<found>.*?)<\/code>/u,
    (await owner.send(`${team}/invitations`)).text,
  );

const memberPath = async (viewer: Browser, team: string, name: string) => {
  const { text } = await viewer.open(team);
  const item = text.split("<li>").find((part) => part.includes(`<span>${name}</span>`)) ?? "";
  return find(/action="(?<found>[^"]*\/members\/[^"/]*)\//u, item);
};

const teamOf = async (owner: Browser, ...others: ReadonlyArray<Browser>) => {
  const team = await createTeam(owner);
  for (const other of others) {
    await other.send(await invite(owner, team));
  }
  return team;
};

class Computer {
  readonly #keys = generateKeyPairSync("ed25519");
  readonly key = Uint8Array.fromBase64(this.#keys.publicKey.export({ format: "jwk" }).x ?? "", {
    alphabet: "base64url",
  }).toHex();
  token = "";

  sign(text: Uint8Array) {
    return new Uint8Array(sign(undefined, text, this.#keys.privateKey));
  }

  async logIn(shown: string, name: string, signer: Computer = this) {
    const code = shown.replaceAll(/[ -]/gu, "");
    const response = await request("/api/login", {
      body: JSON.stringify({
        code: shown,
        key: this.key,
        name,
        signature: signer.sign(new TextEncoder().encode(`yoinkport login ${code}`)).toHex(),
      }),
      headers: { "content-type": "application/json" },
      method: "POST",
    });
    const { error = "", token = "", user = "" } = await response.json<Record<string, string>>();
    this.token = token;
    return { error, status: response.status, user };
  }

  /** The directory with names in place of the identifiers. */
  async directory() {
    const response = await request("/api/directory", {
      headers: { authorization: `Bearer ${this.token}` },
    });
    const body = await response.json<Partial<Directory> & { error?: string }>();
    const { computers = [], error = "", members = [], teams = [], userId, users = [] } = body;
    const names = new Map([...teams, ...users].map(({ id, name }) => [id as string, name]));
    return {
      computers: computers.map((found) => `${names.get(found.userId)}: ${found.name}`),
      error,
      keys: computers.map(({ key }) => key as string),
      members: members.map((found) => `${names.get(found.teamId)}: ${names.get(found.userId)}`),
      status: response.status,
      user: names.get(userId ?? ""),
    };
  }
}

const codeFor = async (user: Browser) =>
  find(/yoinkport login (?<found>[A-Z0-9-]{14})/u, (await user.send("/computers/codes")).text);

const addComputer = async (user: Browser, name: string) => {
  const computer = new Computer();
  await computer.logIn(await codeFor(user), name);
  return computer;
};

describe("sign-in", () => {
  it("shows the person's own page", async () => {
    const browser = new Browser();
    expect((await browser.open("/")).text).toContain("Sign in with GitHub");
    expect((await browser.signIn("ada")).location).toBe("/");
    expect((await browser.open("/")).text).toContain("<small>ada</small>");
  });

  it("ends with the sign-out, also for a copy of the cookie", async () => {
    const ada = await signedIn("ada");
    expect((await ada.send("/sign-out")).text).toContain("Sign in with GitHub");
    expect((await sql("SELECT * FROM sessions")).results).toStrictEqual([]);
  });

  it("ends after its time", async () => {
    const ada = await signedIn("ada");
    await sql("UPDATE sessions SET expires_at = 0");
    expect((await ada.open("/")).text).toContain("Sign in with GitHub");
  });

  it("refuses an answer that this browser did not ask for", async () => {
    const browser = new Browser();
    await browser.open("/sign-in?next=/");
    expect((await browser.open("/sign-in/callback?code=ada&state=other")).status).toBe(502);
    expect((await browser.open("/")).text).toContain("Sign in with GitHub");
  });

  it("refuses a code that GitHub does not know", async () => {
    expect((await new Browser().signIn("nobody")).status).toBe(502);
  });

  it("returns when the person cancels", async () => {
    const answer = await new Browser().open("/sign-in/callback?error=access_denied&state=any");
    expect(answer.location).toBe("/");
  });

  it.each(["https://evil.test/", "//evil.test", String.raw`/\evil.test`, "/teams/../api"])(
    "does not go to %s",
    async (next) => {
      expect((await new Browser().signIn("ada", next)).location).toBe("/");
    },
  );
});

describe("teams", () => {
  it("let a person join with a link, once", async () => {
    const [ada, bob, eve] = [await signedIn("ada"), await signedIn("bob"), await signedIn("eve")];
    const team = await createTeam(ada);
    const link = await invite(ada, team);
    expect((await bob.open(link)).text).toContain("ada invites you");
    expect((await bob.send(link)).text).toContain("<span>bob</span>");
    expect((await ada.open(team)).text).toContain("<span>bob</span>");
    expect((await eve.open(link)).status).toBe(410);
    expect((await eve.send(link)).status).toBe(410);
    expect((await eve.open(team)).status).toBe(404);
  });

  it("show the invitation after the sign-in", async () => {
    const ada = await signedIn("ada");
    const link = await invite(ada, await createTeam(ada));
    const bob = new Browser();
    expect((await bob.open(link)).text).toContain(encodeURIComponent(link));
    expect((await bob.signIn("bob", link)).location).toBe(link);
  });

  it("keep an invitation that a member opens", async () => {
    const [ada, bob] = [await signedIn("ada"), await signedIn("bob")];
    const link = await invite(ada, await createTeam(ada));
    expect((await ada.open(link)).text).toContain("already a member");
    expect((await bob.send(link)).status).toBe(200);
  });

  it("end an invitation that is too old, cancelled, or from a removed owner", async () => {
    const [ada, bob, eve] = [await signedIn("ada"), await signedIn("bob"), await signedIn("eve")];
    const team = await teamOf(ada, bob);

    const old = await invite(ada, team);
    await sql("UPDATE invitations SET expires_at = 0");
    expect((await eve.send(old)).status).toBe(410);

    const cancelled = await invite(ada, team);
    const cancel = find(/action="(?<found>[^"]*\/cancel)"/u, (await ada.open(team)).text);
    await ada.send(cancel);
    expect((await eve.send(cancelled)).status).toBe(410);

    const bobPath = await memberPath(ada, team, "bob");
    await ada.send(`${bobPath}/role`, { role: "owner" });
    const fromBob = await invite(bob, team);
    await ada.send(`${bobPath}/remove`);
    expect((await bob.send(fromBob)).status).toBe(410);
  });

  it("end the invitations of an owner who becomes a member", async () => {
    const [ada, bob, eve] = [await signedIn("ada"), await signedIn("bob"), await signedIn("eve")];
    const team = await teamOf(ada, bob);
    const bobPath = await memberPath(ada, team, "bob");
    await ada.send(`${bobPath}/role`, { role: "owner" });
    const fromBob = await invite(bob, team);
    await ada.send(`${bobPath}/role`, { role: "member" });
    expect((await eve.send(fromBob)).status).toBe(410);
    await ada.send(`${bobPath}/role`, { role: "owner" });
    expect((await eve.send(fromBob)).status).toBe(410);
  });

  it("let only owners change them", async () => {
    const [ada, bob, eve] = [await signedIn("ada"), await signedIn("bob"), await signedIn("eve")];
    const team = await teamOf(ada, bob);
    const adaPath = await memberPath(ada, team, "ada");
    const bobPath = await memberPath(ada, team, "bob");
    await invite(ada, team);
    const cancel = find(/action="(?<found>[^"]*\/cancel)"/u, (await ada.open(team)).text);
    for (const other of [bob, eve]) {
      expect((await other.send(`${team}/invitations`)).status).toBe(404);
      expect((await other.send(`${team}/delete`)).status).toBe(404);
      expect((await other.send(`${adaPath}/remove`)).status).toBe(404);
      expect((await other.send(`${bobPath}/role`, { role: "owner" })).status).toBe(404);
      await other.send(cancel);
    }
    expect((await bob.open(team)).text).not.toContain("Invitations");
    const { text } = await ada.open(team);
    expect(text).toContain("7 days left");
    expect(text).toContain("<span>bob</span>");
  });

  it("always have an owner", async () => {
    const [ada, bob] = [await signedIn("ada"), await signedIn("bob")];
    const team = await teamOf(ada, bob);
    const adaPath = await memberPath(ada, team, "ada");
    expect((await ada.send(`${adaPath}/remove`)).status).toBe(409);
    expect((await ada.send(`${adaPath}/role`, { role: "member" })).status).toBe(409);
    await ada.send(`${await memberPath(ada, team, "bob")}/role`, { role: "owner" });
    expect((await ada.send(`${adaPath}/remove`)).text).toContain("Make a team to share");
    expect((await ada.open(team)).status).toBe(404);
    expect((await bob.open(team)).status).toBe(200);
  });

  it("let a member leave, and an owner delete them", async () => {
    const [ada, bob] = [await signedIn("ada"), await signedIn("bob")];
    const team = await teamOf(ada, bob);
    await bob.send(`${await memberPath(bob, team, "bob")}/remove`);
    expect((await bob.open(team)).status).toBe(404);
    await ada.send(`${team}/delete`);
    expect((await ada.open(team)).status).toBe(404);
  });

  it("show a name as text", async () => {
    const ada = await signedIn("ada");
    await ada.send("/teams", { name: '<img src=x onerror="alert(1)">' });
    const { text } = await ada.open("/");
    expect(text).toContain("&lt;img src=x onerror=&quot;alert(1)&quot;&gt;");
    expect(text).not.toContain("<img");
  });

  it.each(["", "   ", "a\nb", "\u202Eevil", "x".repeat(61)])("refuse the name %j", async (name) => {
    expect((await (await signedIn("ada")).send("/teams", { name })).status).toBe(400);
  });
});

describe("computers", () => {
  it("see the computers of the same user and of the teams", async () => {
    const [ada, bob, eve] = [await signedIn("ada"), await signedIn("bob"), await signedIn("eve")];
    const studio = await addComputer(ada, "studio");
    const laptop = await addComputer(ada, "laptop");
    const lab = await addComputer(bob, "lab");
    await addComputer(eve, "other");

    expect((await studio.directory()).computers).toStrictEqual(["ada: laptop", "ada: studio"]);
    const team = await teamOf(ada, bob);
    const seen = await laptop.directory();
    expect(seen.user).toBe("ada");
    expect(seen.computers).toStrictEqual(["bob: lab", "ada: laptop", "ada: studio"]);
    expect(seen.keys).toStrictEqual([lab.key, laptop.key, studio.key]);
    expect(seen.members.toSorted()).toStrictEqual(["Lab: ada", "Lab: bob"]);

    await ada.send(`${await memberPath(ada, team, "bob")}/remove`);
    const after = await lab.directory();
    expect(after.computers).toStrictEqual(["bob: lab"]);
    expect(after.members).toStrictEqual([]);
  });

  it("use a code once", async () => {
    const code = await codeFor(await signedIn("ada"));
    expect(await new Computer().logIn(code, "studio")).toStrictEqual({
      error: "",
      status: 200,
      user: "ada",
    });
    expect((await new Computer().logIn(code, "other")).error).toBe("CodeOver");
  });

  it("cannot use an old code", async () => {
    const code = await codeFor(await signedIn("ada"));
    await sql("UPDATE login_codes SET expires_at = 0");
    expect((await new Computer().logIn(code, "studio")).error).toBe("CodeOver");
  });

  it("must have the private key, and a wrong signature does not use the code", async () => {
    const code = await codeFor(await signedIn("ada"));
    const computer = new Computer();
    expect((await computer.logIn(code, "studio", new Computer())).error).toBe("WrongSignature");
    expect((await computer.logIn(code, "studio")).status).toBe(200);
  });

  it("have one place, also after a new login of the same or another user", async () => {
    const [ada, bob] = [await signedIn("ada"), await signedIn("bob")];
    const computer = await addComputer(ada, "studio");
    await computer.logIn(await codeFor(ada), "desk");
    const { text } = await ada.open("/");
    expect(text).toContain("<span>desk</span>");
    expect(text).not.toContain("<span>studio</span>");
    await computer.logIn(await codeFor(bob), "desk");
    expect((await ada.open("/")).text).toContain("You have no computers yet");
    expect((await bob.open("/")).text).toContain("<span>desk</span>");
  });

  it("lose the access when their user removes them", async () => {
    const [ada, eve] = [await signedIn("ada"), await signedIn("eve")];
    const computer = await addComputer(ada, "studio");
    const remove = `/computers/${computer.key}/remove`;
    expect((await eve.send(remove)).status).toBe(404);
    expect((await computer.directory()).status).toBe(200);
    await ada.send(remove);
    const answer = await computer.directory();
    expect(answer.status).toBe(401);
    expect(answer.error).toBe("SignedOut");
  });

  it("can log out", async () => {
    const ada = await signedIn("ada");
    const { token } = await addComputer(ada, "studio");
    await request("/api/logout", { headers: { authorization: `Bearer ${token}` }, method: "POST" });
    expect((await ada.open("/")).text).toContain("You have no computers yet");
  });
});

const bytesOf = (key: string) => [...Uint8Array.fromHex(key)];

/** A connection to the relay of one computer, which speaks the protocol of iroh. */
class Visitor {
  readonly #frames: Array<Uint8Array> = [];
  readonly #socket: WebSocket;
  readonly #url: string;

  constructor(owner: string) {
    this.#url = new URL(`/relay/${owner}/`, origin).href;
    this.#socket = new WebSocket(new URL("relay", this.#url).href, [
      "iroh-relay-v3",
      "iroh-relay-v2",
    ]);
    this.#socket.binaryType = "arraybuffer";
    this.#socket.addEventListener("message", ({ data }) => {
      this.#frames.push(new Uint8Array(data as ArrayBuffer));
    });
  }

  get isClosed() {
    return this.#socket.readyState > WebSocket.OPEN;
  }

  async next(): Promise<ReadonlyArray<number>> {
    await vi.waitUntil(() => this.#frames.length > 0, { interval: 2 });
    return [...(this.#frames.shift() ?? [])];
  }

  send(...bytes: ReadonlyArray<number>) {
    this.#socket.send(Uint8Array.from(bytes));
  }

  async answer(computer: Computer, url = this.#url) {
    const [type, ...challenge] = await this.next();
    expect([type, challenge.length]).toStrictEqual([0, 16]);
    const signed = blake3
      .create({ context: new TextEncoder().encode("iroh-relay handshake v3 challenge signature") })
      .update(Uint8Array.from(challenge))
      .update(new TextEncoder().encode(url))
      .digest();
    this.send(1, ...bytesOf(computer.key), 64, ...computer.sign(signed));
  }

  close() {
    this.#socket.close();
  }
}

const isClosed = (visitor: Visitor, timeout = 2000) =>
  vi.waitUntil(() => visitor.isClosed, { interval: 2, timeout });

const visit = async (owner: Computer, computer: Computer) => {
  const visitor = new Visitor(owner.key);
  await visitor.answer(computer);
  expect(await visitor.next()).toStrictEqual([2]);
  return visitor;
};

describe("the relay", () => {
  it("carries data between a computer and its visitors, and not between two visitors", async () => {
    const [ada, bob] = [await signedIn("ada"), await signedIn("bob")];
    await teamOf(ada, bob);
    const studio = await addComputer(ada, "studio");
    const [laptop, lab] = [await addComputer(ada, "laptop"), await addComputer(bob, "lab")];
    const [home, one, other] = [
      await visit(studio, studio),
      await visit(studio, laptop),
      await visit(studio, lab),
    ];
    one.send(4, ...bytesOf(lab.key), 0, 7);
    one.send(4, ...bytesOf(studio.key), 0, 8);
    expect(await home.next()).toStrictEqual([6, ...bytesOf(laptop.key), 0, 8]);
    home.send(5, ...bytesOf(lab.key), 0, 9);
    // The first frame that arrives is not the one of the other visitor.
    expect(await other.next()).toStrictEqual([7, ...bytesOf(studio.key), 0, 9]);
    other.send(9, 1, 2, 3, 4, 5, 6, 7, 8);
    expect(await other.next()).toStrictEqual([10, 1, 2, 3, 4, 5, 6, 7, 8]);
  });

  it("gives the data to the newest connection of a computer", async () => {
    const ada = await signedIn("ada");
    const [studio, laptop] = [await addComputer(ada, "studio"), await addComputer(ada, "laptop")];
    const visitor = await visit(studio, laptop);
    const old = await visit(studio, studio);
    const home = await visit(studio, studio);
    old.close();
    await isClosed(old);
    visitor.send(4, ...bytesOf(studio.key), 0, 1);
    expect(await home.next()).toStrictEqual([6, ...bytesOf(laptop.key), 0, 1]);
  });

  it("still knows the newest connection after a sleep", async () => {
    const ada = await signedIn("ada");
    const [studio, laptop] = [await addComputer(ada, "studio"), await addComputer(ada, "laptop")];
    const visitor = await visit(studio, laptop);
    // The relay keeps connections in no certain order, so one try could pass by accident.
    const homes = [
      await visit(studio, studio),
      await visit(studio, studio),
      await visit(studio, studio),
    ];
    await server.unsafeEvictDurableObject("", "Relay", { name: studio.key });
    visitor.send(4, ...bytesOf(studio.key), 0, 1);
    expect(await homes.at(-1)?.next()).toStrictEqual([6, ...bytesOf(laptop.key), 0, 1]);
  });

  it("closes the connection of a computer that lost its access", async () => {
    const [ada, bob] = [await signedIn("ada"), await signedIn("bob")];
    await teamOf(ada, bob);
    const [studio, lab] = [await addComputer(ada, "studio"), await addComputer(bob, "lab")];
    const home = await visit(studio, studio);
    const visitor = await visit(studio, lab);
    const relays = await server.getDurableObjectNamespace("RELAY");
    const relay = relays.get(relays.idFromName(studio.key)) as unknown as Relay;
    await relay.check();
    expect(visitor.isClosed).toBe(false);
    await sql("DELETE FROM teams");
    await relay.check();
    await isClosed(visitor);
    expect(home.isClosed).toBe(false);
  });

  it("refuses computers that share nothing with the owner", async () => {
    const [ada, eve] = [await signedIn("ada"), await signedIn("eve")];
    const [studio, stranger] = [await addComputer(ada, "studio"), await addComputer(eve, "x")];
    for (const computer of [stranger, new Computer()]) {
      const visitor = new Visitor(studio.key);
      await visitor.answer(computer);
      await isClosed(visitor);
    }
  });

  it("refuses a wrong signature, and one for another relay", async () => {
    const ada = await signedIn("ada");
    const [studio, laptop] = [await addComputer(ada, "studio"), await addComputer(ada, "laptop")];
    const copied = new Visitor(studio.key);
    await copied.answer(laptop, `https://evil.example/relay/${studio.key}/`);
    await isClosed(copied);
    const silent = new Visitor(studio.key);
    await silent.next();
    silent.send(4, ...bytesOf(studio.key), 0, 1);
    await isClosed(silent);
  });

  it("stays open for the owner when strangers fill it", async () => {
    const ada = await signedIn("ada");
    const studio = await addComputer(ada, "studio");
    const strangers = Array.from({ length: 33 }, () => new Visitor(studio.key));
    await Promise.all(strangers.map((stranger) => stranger.next()));
    await vi.waitUntil(() => strangers.filter((stranger) => stranger.isClosed).length === 1);
    await visit(studio, studio);
  });

  it("closes a connection that says nothing", { timeout: 20_000 }, async () => {
    const visitor = new Visitor("0".repeat(64));
    await isClosed(visitor, 15_000);
  });

  it("answers only the protocol that it knows", async () => {
    const address = `/relay/${"0".repeat(64)}`;
    expect((await request(`${address}/relay`)).status).toBe(426);
    expect((await request(`${address}/ping`)).headers.get("access-control-allow-origin")).toBe("*");
    expect((await request("/relay/0/relay")).status).toBe(404);
  });
});

describe("the client", () => {
  const program = `${process.cwd()}/client/target/debug/yoinkport`;
  const homes: Array<string> = [];

  /** The program on one computer, with its own home directory. */
  const install = async () => {
    const home = await mkdtemp(`${tmpdir()}/yoinkport-`);
    homes.push(home);
    const env = { HOME: home, YOINKPORT_SERVER: origin };
    const run = (...words: ReadonlyArray<string>) => {
      const { promise, resolve } = Promise.withResolvers<string>();
      execFile(program, words, { env }, (_error, stdout, stderr) => {
        resolve(stdout + stderr);
      });
      return promise;
    };
    return { account: `${home}/.config/yoinkport/account.json`, run };
  };

  afterAll(() => Promise.all(homes.map((home) => rm(home, { recursive: true }))));

  it("adds a computer, and shows the computers of the team", async () => {
    const [ada, bob] = [await signedIn("ada"), await signedIn("bob")];
    await teamOf(ada, bob);
    await addComputer(bob, "lab");
    const { account, run } = await install();
    expect(await run("computers")).toContain("Run yoinkport login");

    const code = await codeFor(ada);
    expect(await run("login", code.toLowerCase(), "--name", "studio")).toBe(
      "This computer is now in the account of ada.\n",
    );
    expect((await stat(account)).mode % 0o1000).toBe(0o600);
    expect(await run("computers")).toBe(
      "COMPUTER   USER   TEAM\nlab        bob    Lab\nstudio     ada\n",
    );
    expect(await run("login", code)).toContain("This code is wrong, too old or already used");

    await run("login", await codeFor(ada), "--name", "desk");
    expect(await run("computers")).not.toContain("studio");
    expect(await run("logout")).toContain("no longer in your account");
    expect(await run("computers")).toContain("Run yoinkport login");
    expect((await ada.open("/")).text).toContain("You have no computers yet");
  });

  it("knows when its user removed it on the web page", async () => {
    const ada = await signedIn("ada");
    const { run } = await install();
    expect(await run("login", await codeFor(ada))).toContain("account of ada");
    const remove = find(
      /action="(?<found>\/computers\/[^"]*\/remove)"/u,
      (await ada.open("/")).text,
    );
    await ada.send(remove);
    expect(await run("computers")).toContain("Run yoinkport login");
    expect(await run("login", await codeFor(ada))).toContain("account of ada");
  });

  it("explains that the server does not answer", async () => {
    const { run } = await install();
    expect(await run("login", "ABCD", "--server", "http://127.0.0.1:9")).toContain(
      "The server does not answer",
    );
  });
});

describe("protection", () => {
  it("writes no secret to the log", async () => {
    const ada = await signedIn("ada");
    const link = await invite(ada, await createTeam(ada));
    await new Browser().open(link);
    await ada.send(link, {}, "https://evil.test");
    await sql("ALTER TABLE invitations RENAME TO broken");
    const answer = await ada.open(link);
    await sql("ALTER TABLE broken RENAME TO invitations");
    expect(answer.status).toBe(500);
    await expect.poll(() => logged.join("")).toContain("no such table");
    expect(logged.join("")).not.toContain(link.replace("/invitations/", ""));
  });

  it("refuses a large request", async () => {
    const code = await codeFor(await signedIn("ada"));
    const padded = code + " ".repeat(20_000);
    expect((await new Computer().logIn(padded, "studio")).status).toBe(400);
    expect((await new Computer().logIn(`${code} `, "studio")).status).toBe(200);
  });

  it("answers a check that a page exists", async () => {
    const ada = await signedIn("ada");
    expect((await new Browser().open("/", { method: "HEAD" })).status).toBe(200);
    expect((await ada.open("/", { method: "HEAD" })).status).toBe(200);
    expect((await ada.open("/nothing", { method: "HEAD" })).status).toBe(404);
  });

  it("refuses a form from another web page", async () => {
    const ada = await signedIn("ada");
    for (const sender of ["https://evil.test", "null"]) {
      expect((await ada.send("/teams", { name: "Lab" }, sender)).status).toBe(403);
    }
    expect((await ada.open("/")).text).not.toContain("Lab");
  });

  it("gives every answer the same headers", async () => {
    for (const path of ["/", "/style.css", "/nothing", "/api/directory"]) {
      const { headers } = await request(path);
      expect(headers.get("content-security-policy")).toContain("frame-ancestors 'none'");
      expect(headers.get("cache-control")).toBe("no-store");
    }
  });

  it("keeps no secret as readable text", async () => {
    const ada = await signedIn("ada");
    const link = await invite(ada, await createTeam(ada));
    const code = await codeFor(ada);
    const { token } = await addComputer(ada, "studio");
    const tables = ["sessions", "invitations", "login_codes", "computers"];
    const all = await Promise.all(tables.map((table) => sql(`SELECT * FROM ${table}`)));
    const stored = JSON.stringify(all.map(({ results }) => results));
    for (const secret of [link.replace("/invitations/", ""), code.replaceAll("-", ""), token]) {
      expect(stored).not.toContain(secret);
    }
  });
});
