import { expect, it } from "@effect/vitest";
import { Effect, Fiber } from "effect";
import { TestClock } from "effect/testing";

import { open } from "./device.ts";
import { bytes, FakeDevice, silent } from "./test-support.ts";
import type { Submit } from "./usbip.ts";

const transfer: Submit = {
  _tag: "Submit",
  data: bytes(),
  endpoint: 1,
  flags: 0,
  isInput: true,
  isIsochronous: false,
  length: 8,
  sequence: 1,
  setup: { index: 0, request: 0, requestType: 0, value: 0 },
};

const configure = (value: number): Partial<Submit> => ({
  endpoint: 0,
  isInput: false,
  setup: { index: 0, request: 9, requestType: 0x00, value },
});

const openFake = Effect.gen(function* () {
  const fake = new FakeDevice();
  const device = yield* open(fake as unknown as USBDevice, silent);
  const start = (request: Partial<Submit>) =>
    Effect.forkChild(device.submit({ ...transfer, ...request }), { startImmediately: true });
  return { device, fake, start };
});

/** Lets the promises of the fake device finish. */
const settle = TestClock.withLive(Effect.sleep("1 millis"));

it.effect("selects the first configuration when the device has none", () =>
  Effect.gen(function* () {
    const fake = new FakeDevice();
    Reflect.deleteProperty(fake, "configuration");
    yield* open(fake as unknown as USBDevice, silent);
    expect(fake.calls).toStrictEqual(["open", "configure 1"]);
  }),
);

it.effect("gives the data of a cancelled read to the next read", () =>
  Effect.gen(function* () {
    const { fake, start } = yield* openFake;
    const cancelled = yield* start({});
    yield* settle;
    yield* Fiber.interrupt(cancelled);
    const next = yield* start({});
    fake.receive(1, 2, 3);
    expect(yield* Fiber.join(next)).toMatchObject({ data: bytes(1, 2, 3), length: 3, status: 0 });
    expect(fake.calls).toStrictEqual(["open", "claim 0", "in 1 8"]);
  }),
);

it.effect("keeps the rest when the next read is smaller than the cancelled one", () =>
  Effect.gen(function* () {
    const { fake, start } = yield* openFake;
    const cancelled = yield* start({});
    yield* settle;
    yield* Fiber.interrupt(cancelled);
    fake.receive(1, 2, 3);
    yield* settle;
    const reads = yield* Effect.all([start({ length: 2 }), start({ length: 2 })], {
      concurrency: 1,
    });
    const outcomes = yield* Fiber.joinAll(reads);
    expect(outcomes.map(({ data }) => data)).toStrictEqual([bytes(1, 2), bytes(3)]);
  }),
);

it.effect("answers the reads of an endpoint in their order", () =>
  Effect.gen(function* () {
    const { fake, start } = yield* openFake;
    const reads = yield* Effect.all([start({}), start({}), start({})], { concurrency: 1 });
    yield* settle;
    for (const value of [1, 2, 3]) {
      fake.receive(value);
    }
    const outcomes = yield* Fiber.joinAll(reads);
    expect(outcomes.map(({ data }) => data)).toStrictEqual([bytes(1), bytes(2), bytes(3)]);
  }),
);

it.effect("waits while another program uses the interface", () =>
  Effect.gen(function* () {
    const { fake, start } = yield* openFake;
    fake.refusals.push(new DOMException("In use", "NetworkError"));
    const write = yield* start({ data: bytes(1), isInput: false });
    yield* settle;
    expect(fake.calls).toStrictEqual(["open", "refuse"]);
    yield* TestClock.adjust("50 millis");
    yield* settle;
    expect(yield* Fiber.join(write)).toMatchObject({ length: 1, status: 0 });
    expect(fake.calls).toStrictEqual(["open", "refuse", "claim 0", "out 1 1"]);
  }),
);

it.effect("fails at once when the browser protects the interface", () =>
  Effect.gen(function* () {
    const { device, fake } = yield* openFake;
    fake.refusals.push(new DOMException("Protected", "SecurityError"));
    expect(yield* device.submit(transfer)).toMatchObject({ status: -108 });
  }),
);

it.effect("fails when the interface does not exist", () =>
  Effect.gen(function* () {
    const { device, fake } = yield* openFake;
    fake.refusals.push(new DOMException("Missing", "NotFoundError"));
    const setup = { index: 7, request: 1, requestType: 0x21, value: 0 };
    expect(yield* device.submit({ ...transfer, endpoint: 0, setup })).toMatchObject({
      status: -32,
    });
  }),
);

it.effect("answers a waiting read when the configuration changes, and then reads again", () =>
  Effect.gen(function* () {
    const { fake, start } = yield* openFake;
    fake.refusals.push(new DOMException("In use", "NetworkError"));
    const waiting = yield* start({});
    yield* settle;
    yield* start(configure(2));
    expect(yield* Fiber.join(waiting)).toMatchObject({ status: -108 });
    const next = yield* start({});
    yield* settle;
    fake.receive(1);
    expect(yield* Fiber.join(next)).toMatchObject({ data: bytes(1), status: 0 });
  }),
);

it.effect.each([
  ["configuration", { index: 0, request: 9, requestType: 0x00, value: 2 }],
  ["alternate", { index: 0, request: 11, requestType: 0x01, value: 1 }],
] as const)("drops the data of the previous %s", ([, setup]) =>
  Effect.gen(function* () {
    const { device, fake, start } = yield* openFake;
    const cancelled = yield* start({});
    yield* settle;
    yield* Fiber.interrupt(cancelled);
    fake.receive(1);
    yield* settle;
    yield* device.submit({ ...transfer, endpoint: 0, isInput: false, setup });
    const next = yield* start({});
    yield* settle;
    fake.receive(2);
    expect(yield* Fiber.join(next)).toMatchObject({ data: bytes(2) });
  }),
);

it.effect("drops the data of a read that starts during a configuration change", () =>
  Effect.gen(function* () {
    const { fake, start } = yield* openFake;
    const change = yield* start(configure(2));
    const cancelled = yield* start({});
    yield* settle;
    yield* Fiber.join(change);
    yield* Fiber.interrupt(cancelled);
    fake.receive(1);
    const next = yield* start({});
    yield* settle;
    fake.receive(2);
    expect(yield* Fiber.join(next)).toMatchObject({ data: bytes(2) });
  }),
);

it.effect("resets the alternate when the same configuration is selected again", () =>
  Effect.gen(function* () {
    const { device, fake } = yield* openFake;
    const setup = { index: 0, request: 11, requestType: 0x01, value: 3 };
    yield* device.submit({ ...transfer, endpoint: 0, isInput: false, setup });
    yield* device.submit({ ...transfer, ...configure(1) });
    expect(fake.calls.slice(1)).toStrictEqual(["claim 0", "alternate 0 3", "alternate 0 0"]);
  }),
);

it.effect("starts control transfers in their order", () =>
  Effect.gen(function* () {
    const { fake, start } = yield* openFake;
    fake.refusals.push(new DOMException("In use", "NetworkError"));
    const toInterface = { index: 0, request: 1, requestType: 0x21, value: 0 };
    const toDevice = { index: 0, request: 2, requestType: 0x40, value: 0 };
    yield* start({ endpoint: 0, isInput: false, setup: toInterface });
    yield* start({ endpoint: 0, isInput: false, setup: toDevice });
    yield* settle;
    yield* TestClock.adjust("50 millis");
    yield* settle;
    expect(fake.calls.slice(3)).toStrictEqual([
      "control out class interface 0",
      "control out vendor device 0",
    ]);
  }),
);

it.effect("reports a failure of the short packet after the data", () =>
  Effect.gen(function* () {
    const { device, fake } = yield* openFake;
    fake.writeStatuses.push("ok", "stall");
    const outcome = yield* device.submit({
      ...transfer,
      data: new Uint8Array(4),
      flags: 0x40,
      isInput: false,
    });
    expect(outcome).toMatchObject({ length: 4, status: -32 });
  }),
);

it.effect.each([
  [4, ["out 1 4", "out 1 0"]],
  [3, ["out 1 3"]],
] as const)("ends a write of %i bytes with a short packet", ([length, calls]) =>
  Effect.gen(function* () {
    const { device, fake } = yield* openFake;
    yield* device.submit({
      ...transfer,
      data: new Uint8Array(length),
      flags: 0x40,
      isInput: false,
    });
    expect(fake.calls.slice(2)).toStrictEqual(calls);
  }),
);

it.effect.each([
  ["selects the configuration", 0x00, 9, 2, 0, ["configure 2"]],
  ["keeps the configuration", 0x00, 9, 1, 0, []],
  ["selects the alternate", 0x01, 11, 3, 0, ["claim 0", "alternate 0 3"]],
  ["clears a halt", 0x02, 1, 0, 0x81, ["claim 0", "clear in 1"]],
] as const)("%s", ([, requestType, request, value, index, calls]) =>
  Effect.gen(function* () {
    const { device, fake } = yield* openFake;
    const setup = { index, request, requestType, value };
    const outcome = yield* device.submit({ ...transfer, endpoint: 0, isInput: false, setup });
    expect(outcome.status).toBe(0);
    expect(fake.calls.slice(1)).toStrictEqual(calls);
  }),
);

it.effect("passes other control transfers on and reports a stall", () =>
  Effect.gen(function* () {
    const { device, fake } = yield* openFake;
    const setup = { index: 0, request: 1, requestType: 0x21, value: 0 };
    const outcome = yield* device.submit({ ...transfer, endpoint: 0, isInput: false, setup });
    expect(outcome.status).toBe(-32);
    expect(fake.calls).toStrictEqual(["open", "claim 0", "control out class interface 0"]);
  }),
);
