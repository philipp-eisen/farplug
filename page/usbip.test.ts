import { expect, it } from "@effect/vitest";
import { Effect } from "effect";

import { make } from "./byte-reader.ts";
import { encodeSubmitted, encodeUnlinked, readRequest, type Submit } from "./usbip.ts";

const fromHex = (text: string) => Uint8Array.fromHex(text.replaceAll(/\s/gu, ""));

/** Gives the stream in pieces of `size` bytes, as a network does. */
const parse = (stream: Uint8Array, size: number) => {
  let at = 0;
  const pull = Effect.sync(() => {
    at += size;
    return [stream.subarray(at - size, at)];
  });
  return pull.pipe(make, readRequest);
};

const WRITE = `
  00000001 00000007 00010001 00000000 00000002 00000040 00000003 00000000 ffffffff 00000000
  0000000000000000 aabbcc
`;
const READ_DESCRIPTOR = `
  00000001 00000001 00010001 00000001 00000000 00000200 00000040 00000000 00000000 00000000
  8006000109044000
`;
const UNLINK = `
  00000002 00000009 00010001 00000000 00000000 00000007 00000000 00000000 00000000 00000000
  0000000000000000
`;

const submit: Submit = {
  _tag: "Submit",
  data: new Uint8Array(0),
  endpoint: 1,
  flags: 0,
  isInput: true,
  isIsochronous: false,
  length: 4,
  sequence: 7,
  setup: { index: 0, request: 0, requestType: 0, value: 0 },
};

it.effect.each([1, 5, 48, 4096])("reads a write that arrives in pieces of %i bytes", (size) =>
  Effect.gen(function* () {
    expect(yield* parse(fromHex(WRITE), size)).toStrictEqual({
      ...submit,
      data: fromHex("aabbcc"),
      endpoint: 2,
      flags: 0x40,
      isInput: false,
      length: 3,
    });
  }),
);

it.effect("reads a control transfer, whose setup is little-endian", () =>
  Effect.gen(function* () {
    expect(yield* parse(fromHex(READ_DESCRIPTOR), 4096)).toMatchObject({
      isInput: true,
      length: 64,
      setup: { index: 0x0409, request: 6, requestType: 0x80, value: 0x0100 },
    });
  }),
);

it.effect("reads a cancellation", () =>
  Effect.gen(function* () {
    const request = yield* parse(fromHex(UNLINK), 4096);
    expect(request).toStrictEqual({ _tag: "Unlink", sequence: 9, target: 7 });
  }),
);

it.effect("refuses an unknown command", () =>
  Effect.gen(function* () {
    const error = yield* Effect.flip(parse(new Uint8Array(48).fill(1), 48));
    expect(error).toMatchObject({ _tag: "ProtocolError", command: 0x01010101 });
  }),
);

it("answers a read with its data", () => {
  const outcome = { data: fromHex("0102"), length: 2, status: 0 };
  expect(encodeSubmitted(submit, outcome)).toStrictEqual([
    fromHex(`
      00000003 00000007 00000000 00000000 00000000 00000000 00000002 00000000 00000000 00000000
      0000000000000000 0102
    `),
  ]);
});

it("reports a short read as an error only on request", () => {
  const [reply] = encodeSubmitted(
    { ...submit, flags: 1 },
    { data: fromHex("0102"), length: 2, status: 0 },
  );
  expect(new DataView(reply.buffer).getInt32(20)).toBe(-121);
});

it("splits a reply that is too large for one message", () => {
  const data = new Uint8Array(150_000);
  const messages = encodeSubmitted(submit, { data, length: data.byteLength, status: 0 });
  expect(messages.map(({ byteLength }) => byteLength)).toStrictEqual([65_536, 65_536, 18_976]);
});

it.each([
  [true, -104],
  [false, 0],
])("answers a cancellation of an active transfer (%s) with %i", (wasActive, status) => {
  const [reply] = encodeUnlinked({ _tag: "Unlink", sequence: 9, target: 7 }, wasActive);
  const view = new DataView(reply.buffer);
  expect([view.getUint32(0), view.getUint32(4), view.getInt32(20)]).toStrictEqual([4, 9, status]);
});
