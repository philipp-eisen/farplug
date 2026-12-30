import { Effect, Semaphore } from "effect";

import { type Listener, make as makeClaims } from "./claims.ts";
import { make as makeConfiguration } from "./configuration.ts";
import { makeControl } from "./control.ts";
import { type Input, make as makeInput } from "./input.ts";
import { inputOutcome } from "./outcome.ts";
import { make as makeWrite } from "./output.ts";
import { attempt, type UsbError } from "./usb.ts";
import { failed, type Outcome, Status, type Submit } from "./usbip.ts";

/**
 * The browser refuses all transfers to a device without a configuration, also those that read its
 * descriptors. macOS selects none if it has no driver for the device.
 */
const configureFirst = (device: USBDevice): Effect.Effect<void, UsbError> => {
  const [first] = device.configurations;
  return first === undefined || device.configuration?.configurationValue !== undefined
    ? Effect.void
    : attempt(() => device.selectConfiguration(first.configurationValue));
};

/** Opens the device until the scope closes. */
export const open = Effect.fnUntraced(function* (device: USBDevice, listener: Listener) {
  yield* Effect.acquireRelease(
    attempt(() => device.open()),
    () => Effect.ignore(attempt(() => device.close())),
  );
  yield* configureFirst(device);
  const scope = yield* Effect.scope;
  const inputs = new Map<number, Input>();
  const claims = yield* makeClaims(device, listener);
  const configuration = makeConfiguration(device, claims, ({ alternates }) => {
    for (const { direction, endpointNumber } of alternates.flatMap(({ endpoints }) => endpoints)) {
      if (direction === "in") {
        inputs.delete(endpointNumber);
      }
    }
  });
  const control = makeControl(device, claims, configuration);
  const write = makeWrite(device, claims);
  // Some of these transfers wait for a claim, and the later ones must not pass them.
  const controlOrder = yield* Semaphore.make(1);

  const transferIn = (endpoint: number, length: number): Effect.Effect<Outcome> =>
    claims.claimEndpoint(endpoint, "in").pipe(
      Effect.andThen(attempt(() => device.transferIn(endpoint, length))),
      Effect.map(inputOutcome),
      Effect.orElseSucceed(() => failed(Status.gone)),
    );

  const read = Effect.fnUntraced(function* ({ endpoint, length }: Submit) {
    const input = inputs.get(endpoint) ?? makeInput(scope, (size) => transferIn(endpoint, size));
    inputs.set(endpoint, input);
    return yield* input.read(length);
  });

  const submit = (request: Submit): Effect.Effect<Outcome> => {
    if (request.endpoint === 0) {
      return controlOrder
        .withPermit(control(request))
        .pipe(Effect.orElseSucceed(() => failed(Status.stalled)));
    }
    if (request.isIsochronous) {
      return Effect.succeed(failed(Status.stalled));
    }
    return request.isInput
      ? read(request)
      : Effect.orElseSucceed(write(request), () => failed(Status.gone));
  };

  return { submit };
});
