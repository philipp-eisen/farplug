import { blake3 } from "@noble/hashes/blake3.js";
import { DurableObject } from "cloudflare:workers";

/**
 * Carries encrypted data between computers that cannot connect directly. It speaks the relay
 * protocol of iroh. Each computer has its own object, and the others visit it there. So a message
 * never goes from one object to another, and no object has the traffic of all computers.
 *
 * It uses no Effect, because it runs one time for each message, and Cloudflare calls the methods.
 */

const VERSION = "iroh-relay-v3";
const CONTEXT = new TextEncoder().encode("iroh-relay handshake v3 challenge signature");

const Frame = {
  answer: 1,
  challenge: 0,
  confirmed: 2,
  datagram: 4,
  datagrams: 5,
  ping: 9,
  pong: 10,
};
/** From `datagram` and `datagrams`, which a computer sends, to the ones that it receives. */
const DELIVERED = 2;

const KEY_LENGTH = 32;
const SIGNATURE_LENGTH = 64;
/** A type, the key, the length of the signature, and the signature. */
const SIGNATURE_AT = 1 + KEY_LENGTH + 1;
const ANSWER_LENGTH = SIGNATURE_AT + SIGNATURE_LENGTH;

const ANSWER_WITHIN = 10_000;
/** Everybody can connect, but only computers that share devices with the owner can stay. */
const MAX_UNKNOWN = 32;

const REFUSED = 1008;

interface Unknown {
  readonly challenge: Uint8Array;
  readonly since: number;
  /** The address of this relay, as the computer knows it. */
  readonly url: string;
}

interface Known {
  readonly key: string;
}

/** What Cloudflare keeps with a connection while the object sleeps. */
type Guest = { readonly owner: string } & (Known | Unknown);

interface Peer {
  readonly key: Uint8Array;
  /** The only computer to which this one can send. The owner can send to all. */
  readonly only: string | undefined;
}

const guestOf = (socket: WebSocket): Guest => socket.deserializeAttachment() as Guest;

const isUnknown = (guest: Guest): guest is Guest & Unknown => "challenge" in guest;

const isSigned = async (answer: Uint8Array, { challenge, url }: Unknown): Promise<boolean> => {
  const text = blake3
    .create({ context: CONTEXT })
    .update(challenge)
    .update(new TextEncoder().encode(url))
    .digest();
  const raw = answer.subarray(1, 1 + KEY_LENGTH);
  const key = await crypto.subtle.importKey("raw", raw, "Ed25519", false, ["verify"]);
  return crypto.subtle.verify("Ed25519", key, answer.subarray(SIGNATURE_AT), text);
};

export class Relay extends DurableObject {
  readonly #sockets = new Map<string, WebSocket>();
  readonly #peers = new Map<WebSocket, Peer>();

  constructor(state: DurableObjectState, env: Cloudflare.Env) {
    super(state, env);
    for (const socket of state.getWebSockets()) {
      const guest = guestOf(socket);
      if (!isUnknown(guest)) {
        this.#add(socket, guest.owner, guest.key);
      }
    }
  }

  override async fetch(request: Request): Promise<Response> {
    const url = new URL("./", request.url).href;
    const owner = url.split("/").at(-2) ?? "";
    const { 0: client, 1: server } = new WebSocketPair();
    const challenge = crypto.getRandomValues(new Uint8Array(16));
    this.#makeSpace();
    this.ctx.acceptWebSocket(server);
    server.serializeAttachment({ challenge, owner, since: Date.now(), url } satisfies Guest);
    server.send(Uint8Array.of(Frame.challenge, ...challenge));
    if ((await this.ctx.storage.getAlarm()) === null) {
      await this.ctx.storage.setAlarm(Date.now() + ANSWER_WITHIN);
    }
    return new Response(undefined, {
      headers: { "sec-websocket-protocol": VERSION },
      status: 101,
      webSocket: client,
    });
  }

  override async webSocketMessage(socket: WebSocket, message: ArrayBuffer | string): Promise<void> {
    if (typeof message === "string") {
      socket.close(REFUSED);
      return;
    }
    const frame = new Uint8Array(message);
    const sender = this.#peers.get(socket);
    if (sender === undefined) {
      await this.#greet(socket, frame);
    } else if (frame[0] === Frame.ping) {
      frame[0] = Frame.pong;
      socket.send(frame);
    } else if (frame[0] === Frame.datagram || frame[0] === Frame.datagrams) {
      this.#deliver(sender, frame);
    }
  }

  override webSocketClose(socket: WebSocket): void {
    // The other side waits for this answer.
    socket.close();
    const peer = this.#peers.get(socket);
    this.#peers.delete(socket);
    // The same computer can have a newer connection.
    if (peer !== undefined && this.#sockets.get(peer.key.toHex()) === socket) {
      this.#sockets.delete(peer.key.toHex());
    }
  }

  /** Closes the connections that did not say who they are. */
  override async alarm(): Promise<void> {
    const unknown = this.#unknown();
    const late = unknown.filter(({ since }) => since + ANSWER_WITHIN <= Date.now());
    for (const { socket } of late) {
      socket.close(REFUSED);
    }
    if (late.length < unknown.length) {
      await this.ctx.storage.setAlarm(Date.now() + ANSWER_WITHIN);
    }
  }

  #unknown(): ReadonlyArray<{ readonly since: number; readonly socket: WebSocket }> {
    return this.ctx
      .getWebSockets()
      .filter(({ readyState }) => readyState === WebSocket.OPEN)
      .flatMap((socket) => {
        const guest = guestOf(socket);
        return isUnknown(guest) ? [{ since: guest.since, socket }] : [];
      })
      .toSorted((one, other) => one.since - other.since);
  }

  /** The oldest unknown connection makes space for a new one, so nobody can keep the others out. */
  #makeSpace(): void {
    const unknown = this.#unknown();
    for (const { socket } of unknown.slice(0, Math.max(0, unknown.length - MAX_UNKNOWN + 1))) {
      socket.close(REFUSED);
    }
  }

  #add(socket: WebSocket, owner: string, key: string): void {
    this.#sockets.set(key, socket);
    this.#peers.set(socket, {
      key: Uint8Array.fromHex(key),
      only: key === owner ? undefined : owner,
    });
  }

  /** A frame has its type, the key of the other computer, and data that only that computer can read. */
  #deliver({ key, only }: Peer, frame: Uint8Array): void {
    const to = frame.subarray(1, 1 + KEY_LENGTH).toHex();
    if (only === undefined || only === to) {
      frame[0] = (frame[0] ?? 0) + DELIVERED;
      frame.set(key, 1);
      // Without the other computer, the data is lost, as on any network.
      this.#sockets.get(to)?.send(frame);
    }
  }

  async #greet(socket: WebSocket, answer: Uint8Array): Promise<void> {
    const guest = guestOf(socket);
    const isAnswer = answer[0] === Frame.answer && answer.length === ANSWER_LENGTH;
    if (!isUnknown(guest) || !isAnswer || !(await isSigned(answer, guest))) {
      socket.close(REFUSED);
      return;
    }
    const key = answer.subarray(1, 1 + KEY_LENGTH).toHex();
    if (!(await this.#canVisit(key, guest.owner))) {
      socket.close(REFUSED);
      return;
    }
    socket.serializeAttachment({ key, owner: guest.owner } satisfies Guest);
    this.#add(socket, guest.owner, key);
    socket.send(Uint8Array.of(Frame.confirmed));
  }

  /** The computers of one user can, and the ones of users with the same team. */
  async #canVisit(visitor: string, owner: string): Promise<boolean> {
    const found = await this.env.DB.prepare(
      `SELECT 1 FROM computers AS visitor JOIN computers AS owner
       WHERE visitor.key = ? AND owner.key = ? AND (
         visitor.user_id = owner.user_id OR EXISTS (
           SELECT 1 FROM members AS one JOIN members AS other USING (team_id)
           WHERE one.user_id = visitor.user_id AND other.user_id = owner.user_id
         )
       )`,
    )
      .bind(visitor, owner)
      .first();
    return found !== null;
  }
}

const ADDRESS = /^\/relay\/(?<owner>[0-9a-f]{64})\/(?<action>ping|relay)$/u;

/** Answers a request for the relay, or nothing if it is for another part of the server. */
export const relay = (
  request: Request,
  env: Cloudflare.Env,
): Promise<Response> | Response | undefined => {
  const { action, owner } = ADDRESS.exec(new URL(request.url).pathname)?.groups ?? {};
  if (owner === undefined) {
    return undefined;
  }
  // With this, iroh measures how far away the relay is.
  if (action === "ping") {
    return new Response(undefined, { headers: { "access-control-allow-origin": "*" } });
  }
  const versions = request.headers.get("sec-websocket-protocol")?.split(/, */u) ?? [];
  if (request.headers.get("upgrade") !== "websocket" || !versions.includes(VERSION)) {
    return new Response(undefined, { status: 426 });
  }
  return env.RELAY.getByName(owner).fetch(request);
};
