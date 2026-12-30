import { Effect, Fiber, Schedule } from "effect";

import { attempt, UsbError } from "./usb.ts";

/** Short, because macOS starts its own program again as soon as the person stops it. */
const RETRY_INTERVAL = "50 millis";

/** What the page tells the person about the device. */
export interface Listener {
  readonly onBusy: Effect.Effect<void>;
  readonly onFree: Effect.Effect<void>;
}

export interface Claims {
  readonly claim: (interfaceNumber: number) => Effect.Effect<void, UsbError>;
  readonly claimEndpoint: (
    number: number,
    direction: USBDirection,
  ) => Effect.Effect<USBEndpoint, UsbError>;
  readonly releaseAll: Effect.Effect<void, UsbError>;
}

/**
 * Takes interfaces from this computer when the first transfer needs them. Another program on this
 * computer can use the interface. The transfer then waits, as it does for a device that is busy,
 * and the person can stop that program.
 */
export const make = Effect.fnUntraced(function* (device: USBDevice, listener: Listener) {
  const scope = yield* Effect.scope;
  const claims = new Map<number, Fiber.Fiber<void, UsbError>>();

  const start = (interfaceNumber: number): Effect.Effect<Fiber.Fiber<void, UsbError>> =>
    attempt(() => device.claimInterface(interfaceNumber)).pipe(
      // The browser refuses to change the configuration during a claim.
      Effect.uninterruptible,
      Effect.tapError(({ isBusy }) => (isBusy ? listener.onBusy : Effect.void)),
      Effect.retry({
        schedule: Schedule.spaced(RETRY_INTERVAL),
        while: ({ isBusy }) => isBusy,
      }),
      Effect.andThen(listener.onFree),
      Effect.forkIn(scope, { startImmediately: true }),
    );

  const claim = Effect.fnUntraced(function* (interfaceNumber: number) {
    const claiming = claims.get(interfaceNumber) ?? (yield* start(interfaceNumber));
    claims.set(interfaceNumber, claiming);
    // A new configuration interrupts the claim, but the transfer must still get an answer.
    yield* Fiber.join(claiming).pipe(Effect.catchCause((cause) => UsbError.make({ cause })));
  });

  const claimEndpoint = Effect.fnUntraced(function* (number: number, direction: USBDirection) {
    for (const { alternate, interfaceNumber } of device.configuration?.interfaces ?? []) {
      const endpoint = alternate.endpoints.find(
        (candidate) => candidate.endpointNumber === number && candidate.direction === direction,
      );
      if (endpoint !== undefined) {
        yield* claim(interfaceNumber);
        return endpoint;
      }
    }
    return yield* UsbError.make({ cause: `No ${direction} endpoint ${number}` });
  });

  const releaseAll = Effect.gen(function* () {
    yield* Fiber.interruptAll(claims.values());
    claims.clear();
    for (const { claimed, interfaceNumber } of device.configuration?.interfaces ?? []) {
      if (claimed) {
        yield* attempt(() => device.releaseInterface(interfaceNumber));
      }
    }
  });

  return { claim, claimEndpoint, releaseAll } satisfies Claims;
});
