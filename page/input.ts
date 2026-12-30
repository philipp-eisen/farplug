import { Deferred, Effect, type Scope } from "effect";

import { type Outcome, Status } from "./usbip.ts";

interface Waiting {
  readonly length: number;
  readonly outcome: Deferred.Deferred<Outcome>;
}

/** The reads from one endpoint, which give the data in the order of the requests. */
export interface Input {
  readonly read: (length: number) => Effect.Effect<Outcome>;
}

/**
 * WebUSB cannot cancel a transfer, and programs do that all the time, for example after a timeout.
 * The transfer then stays active, and its data goes to the next request. Otherwise it would be lost.
 */
export const make = (
  scope: Scope.Scope,
  transfer: (length: number) => Effect.Effect<Outcome>,
): Input => {
  const waiting: Array<Waiting> = [];
  const arrived: Array<Outcome> = [];
  let active = 0;

  const match = (): void => {
    while (waiting.length > 0 && arrived.length > 0) {
      const [request] = waiting.splice(0, 1);
      const [outcome] = arrived.splice(0, 1);
      if (request !== undefined && outcome !== undefined) {
        const { length } = request;
        if (outcome.length > length) {
          const rest = outcome.data.subarray(length);
          arrived.unshift({ ...outcome, data: rest, length: rest.byteLength });
          const data = outcome.data.subarray(0, length);
          Deferred.doneUnsafe(request.outcome, Effect.succeed({ data, length, status: Status.ok }));
        } else {
          Deferred.doneUnsafe(request.outcome, Effect.succeed(outcome));
        }
      }
    }
  };

  const start = Effect.fnUntraced(function* (length: number) {
    active += 1;
    const outcome = yield* transfer(length);
    active -= 1;
    arrived.push(outcome);
    match();
  });

  const read = Effect.fnUntraced(function* (length: number) {
    const request: Waiting = { length, outcome: yield* Deferred.make<Outcome>() };
    waiting.push(request);
    match();
    if (active < waiting.length) {
      yield* Effect.forkIn(start(length), scope, { startImmediately: true });
    }
    return yield* Deferred.await(request.outcome).pipe(
      Effect.onInterrupt(() =>
        Effect.sync(() => {
          waiting.splice(waiting.indexOf(request), 1);
        }),
      ),
    );
  });

  return { read };
};
