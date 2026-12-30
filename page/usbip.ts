/**
 * The part of the USB/IP protocol that serves an attached device.
 * https://docs.kernel.org/usb/usbip_protocol.html
 */
import { Effect, Schema } from "effect";

import type { ByteReader } from "./byte-reader.ts";

const HEADER_LENGTH = 48;
const SETUP_OFFSET = 40;
const ISOCHRONOUS_PACKET_LENGTH = 16;
const INPUT = 1;

/** The host refuses larger WebSocket messages. */
const MAX_MESSAGE_LENGTH = 65_536;

const Command = { submit: 1, submitted: 3, unlink: 2, unlinked: 4 } as const;

/** The Linux error numbers for the result of a transfer. */
export const Status = {
  cancelled: -104,
  gone: -108,
  ok: 0,
  overflowed: -75,
  short: -121,
  stalled: -32,
} as const;

export const Flag = { shortIsError: 0x01, zeroPacket: 0x40 } as const;

/** The first eight bytes of a control transfer. */
export interface Setup {
  readonly index: number;
  readonly request: number;
  readonly requestType: number;
  readonly value: number;
}

/** A transfer to an endpoint. Endpoint zero is for control transfers. */
export interface Submit {
  readonly _tag: "Submit";
  readonly data: Uint8Array<ArrayBuffer>;
  readonly endpoint: number;
  readonly flags: number;
  readonly isInput: boolean;
  readonly isIsochronous: boolean;
  /** The size of the data, or of the buffer for it. */
  readonly length: number;
  readonly sequence: number;
  readonly setup: Setup;
}

/** Cancels the transfer with the sequence number `target`. */
export interface Unlink {
  readonly _tag: "Unlink";
  readonly sequence: number;
  readonly target: number;
}

export interface Outcome {
  readonly data: Uint8Array;
  readonly length: number;
  readonly status: number;
}

class ProtocolError extends Schema.TaggedError<ProtocolError, { readonly brand: unique symbol }>()(
  "ProtocolError",
  { command: Schema.Finite },
) {}

export const EMPTY = new Uint8Array(0);

export const failed = (status: number): Outcome => ({ data: EMPTY, length: 0, status });

const viewOf = (bytes: Uint8Array<ArrayBuffer>): DataView =>
  new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);

export const readRequest = Effect.fnUntraced(function* <E, R>(reader: ByteReader<E, R>) {
  const header = yield* Effect.map(reader.take(HEADER_LENGTH), viewOf);
  const command = header.getUint32(0);
  const sequence = header.getUint32(4);
  if (command === Command.unlink) {
    return { _tag: "Unlink", sequence, target: header.getUint32(20) } satisfies Unlink;
  }
  if (command !== Command.submit) {
    return yield* ProtocolError.make({ command });
  }
  const isInput = header.getUint32(12) === INPUT;
  const length = header.getUint32(24);
  // The kernel writes 0 or -1 for a transfer that is not isochronous.
  const packets = Math.max(0, header.getInt32(32));
  const data = isInput ? EMPTY : yield* reader.take(length);
  yield* reader.take(packets * ISOCHRONOUS_PACKET_LENGTH);
  return {
    _tag: "Submit",
    data,
    endpoint: header.getUint32(16),
    flags: header.getUint32(20),
    isInput,
    isIsochronous: packets > 0,
    length,
    sequence,
    setup: {
      index: header.getUint16(SETUP_OFFSET + 4, true),
      request: header.getUint8(SETUP_OFFSET + 1),
      requestType: header.getUint8(SETUP_OFFSET),
      value: header.getUint16(SETUP_OFFSET + 2, true),
    },
  } satisfies Submit;
});

type Messages = [Uint8Array<ArrayBuffer>, ...Array<Uint8Array<ArrayBuffer>>];

const encode = (command: number, sequence: number, outcome: Outcome): Messages => {
  const reply = new Uint8Array(HEADER_LENGTH + outcome.data.byteLength);
  const header = viewOf(reply);
  header.setUint32(0, command);
  header.setUint32(4, sequence);
  header.setInt32(20, outcome.status);
  header.setUint32(24, outcome.length);
  reply.set(outcome.data, HEADER_LENGTH);
  const messages: Messages = [reply.subarray(0, MAX_MESSAGE_LENGTH)];
  for (let at = MAX_MESSAGE_LENGTH; at < reply.byteLength; at += MAX_MESSAGE_LENGTH) {
    messages.push(reply.subarray(at, at + MAX_MESSAGE_LENGTH));
  }
  return messages;
};

export const encodeSubmitted = (request: Submit, outcome: Outcome): Messages => {
  const isShort =
    request.isInput &&
    (request.flags & Flag.shortIsError) !== 0 &&
    outcome.status === Status.ok &&
    outcome.length < request.length;
  return encode(
    Command.submitted,
    request.sequence,
    isShort ? { ...outcome, status: Status.short } : outcome,
  );
};

/** Tells the kernel whether the transfer was still active when its cancellation arrived. */
export const encodeUnlinked = (request: Unlink, wasActive: boolean): Messages =>
  encode(Command.unlinked, request.sequence, failed(wasActive ? Status.cancelled : Status.ok));
