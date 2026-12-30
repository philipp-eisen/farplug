import { Effect } from "effect";

import type { Claims } from "./claims.ts";
import type { Configuration } from "./configuration.ts";
import { inputOutcome, outputOutcome } from "./outcome.ts";
import { attempt, type UsbError } from "./usb.ts";
import { failed, type Outcome, type Setup, Status, type Submit } from "./usbip.ts";

const TYPES = ["standard", "class", "vendor"] as const;
const RECIPIENTS = ["device", "interface", "endpoint", "other"] as const;

/** An endpoint in the index of a control transfer. */
const endpointOf = (index: number): { direction: USBDirection; number: number } => ({
  direction: (index & 0x80) === 0 ? "out" : "in",
  number: index & 0x0f,
});

/** The transfers to endpoint zero, which every device has. */
export const makeControl = (
  device: USBDevice,
  { claim, claimEndpoint }: Claims,
  { configure, selectAlternate }: Configuration,
): ((request: Submit) => Effect.Effect<Outcome, UsbError>) => {
  /** The browser must know about these requests, so it has a method for each. */
  const change = (setup: Setup): Effect.Effect<void, UsbError> | undefined => {
    const { index, request, requestType, value } = setup;
    if (requestType === 0x00 && request === 9) {
      return configure(value);
    }
    if (requestType === 0x01 && request === 11) {
      return selectAlternate(index, value);
    }
    if (requestType === 0x02 && request === 1 && value === 0) {
      const { direction, number } = endpointOf(index);
      const clear = attempt(() => device.clearHalt(direction, number));
      return Effect.andThen(claimEndpoint(number, direction), clear);
    }
    return undefined;
  };

  const transfer = Effect.fnUntraced(function* ({ data, isInput, length, setup }: Submit) {
    const { index, request, requestType, value } = setup;
    const type = TYPES[(requestType >> 5) & 3];
    const recipient = RECIPIENTS[requestType & 0x1f];
    if (type === undefined || recipient === undefined) {
      return failed(Status.stalled);
    }
    if (recipient === "interface") {
      yield* claim(index & 0xff);
    }
    const { direction, number } = endpointOf(index);
    if (recipient === "endpoint" && number !== 0) {
      yield* claimEndpoint(number, direction);
    }
    const parameters = { index, recipient, request, requestType: type, value };
    return yield* isInput
      ? Effect.map(
          attempt(() => device.controlTransferIn(parameters, length)),
          inputOutcome,
        )
      : Effect.map(
          attempt(() => device.controlTransferOut(parameters, data)),
          outputOutcome,
        );
  });

  return (request) => {
    const changed = change(request.setup);
    return changed === undefined ? transfer(request) : Effect.as(changed, failed(Status.ok));
  };
};
