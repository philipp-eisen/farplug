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
  readonly configure: (value: number) => Effect.Effect<void, UsbError>;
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
      Effect.tapError(({ isProtected }) => (isProtected ? Effect.void : listener.onBusy)),
      Effect.retry({
        schedule: Schedule.spaced(RETRY_INTERVAL),
        while: ({ isProtected }) => !isProtected,
      }),
      Effect.andThen(listener.onFree),
      Effect.forkIn(scope, { startImmediately: true }),
    );

  const claim = Effect.fnUntraced(function* (interfaceNumber: number) {
    const claiming = claims.get(interfaceNumber) ?? (yield* start(interfaceNumber));
    claims.set(interfaceNumber, claiming);
    yield* Fiber.join(claiming);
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

  const configure = Effect.fnUntraced(function* (value: number) {
    // Zero removes the configuration, which the kernel does when a program lets go of the device.
    if (value === 0 || value === device.configuration?.configurationValue) {
      return;
    }
    yield* Fiber.interruptAll(claims.values());
    claims.clear();
    for (const { claimed, interfaceNumber } of device.configuration?.interfaces ?? []) {
      if (claimed) {
        yield* attempt(() => device.releaseInterface(interfaceNumber));
      }
    }
    yield* attempt(() => device.selectConfiguration(value));
  });

  return { claim, claimEndpoint, configure } satisfies Claims;
});
