import { Effect } from "effect";

import type { Claims } from "./claims.ts";
import { outputOutcome } from "./outcome.ts";
import { attempt, type UsbError } from "./usb.ts";
import { EMPTY, Flag, type Outcome, type Submit } from "./usbip.ts";

/** The writes to all endpoints except zero. */
export const make = (
  device: USBDevice,
  { claimEndpoint }: Claims,
): ((request: Submit) => Effect.Effect<Outcome, UsbError>) =>
  Effect.fnUntraced(function* ({ data, endpoint, flags }) {
    const { packetSize } = yield* claimEndpoint(endpoint, "out");
    const needsEnd =
      (flags & Flag.zeroPacket) !== 0 && data.byteLength > 0 && data.byteLength % packetSize === 0;
    const [result, end] = yield* attempt(() =>
      Promise.all([
        device.transferOut(endpoint, data),
        needsEnd ? device.transferOut(endpoint, EMPTY) : undefined,
      ]),
    );
    const outcome = outputOutcome(result);
    return end === undefined || end.status === "ok"
      ? outcome
      : { ...outcome, status: outputOutcome(end).status };
  });
