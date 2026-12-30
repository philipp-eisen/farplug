import { Effect } from "effect";

import { type Listener, make as makeClaims } from "./claims.ts";
import { makeControl } from "./control.ts";
import { type Input, make as makeInput } from "./input.ts";
import { inputOutcome, outputOutcome } from "./outcome.ts";
import { attempt } from "./usb.ts";
import { EMPTY, failed, Flag, type Outcome, Status, type Submit } from "./usbip.ts";

/** Opens the device until the scope closes. */
export const open = Effect.fnUntraced(function* (device: USBDevice, listener: Listener) {
  yield* Effect.acquireRelease(
    attempt(() => device.open()),
    () => Effect.ignore(attempt(() => device.close())),
  );
  const scope = yield* Effect.scope;
  const claims = yield* makeClaims(device, listener);
  const { claimEndpoint } = claims;
  const control = makeControl(device, claims);
  const inputs = new Map<number, Input>();

  const write = Effect.fnUntraced(function* ({ data, endpoint, flags }: Submit) {
    const { packetSize } = yield* claimEndpoint(endpoint, "out");
    const needsEnd =
      (flags & Flag.zeroPacket) !== 0 && data.byteLength > 0 && data.byteLength % packetSize === 0;
    const [result] = yield* attempt(() =>
      Promise.all([
        device.transferOut(endpoint, data),
        needsEnd ? device.transferOut(endpoint, EMPTY) : undefined,
      ]),
    );
    return outputOutcome(result);
  });

  const transferIn = (endpoint: number, length: number): Effect.Effect<Outcome> =>
    claimEndpoint(endpoint, "in").pipe(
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
      return Effect.orElseSucceed(control(request), () => failed(Status.stalled));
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
