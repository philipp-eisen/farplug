import { Effect, FiberMap } from "effect";
import { Socket } from "effect/socket";

import { make as makeByteReader } from "./byte-reader.ts";
import type { Listener } from "./claims.ts";
import { open } from "./device.ts";
import { encodeSubmitted, encodeUnlinked, readRequest } from "./usbip.ts";

/** Answers the USB/IP requests that arrive at `url`, until the device or the connection fails. */
export const lend = Effect.fnUntraced(function* (
  url: string,
  usbDevice: USBDevice,
  listener: Listener,
) {
  const device = yield* open(usbDevice, listener);
  const socket = yield* Socket.makeWebSocket(url);
  const pull = yield* Socket.readerBytes(socket);
  const reader = makeByteReader(pull);
  const writer = yield* socket.writer;
  yield* listener.onFree;
  const transfers = yield* FiberMap.make<number>();

  const serve = Effect.gen(function* () {
    const request = yield* readRequest(reader);
    if (request._tag === "Unlink") {
      const wasActive = yield* FiberMap.has(transfers, request.target);
      yield* FiberMap.remove(transfers, request.target);
      return yield* writer.writeAll(encodeUnlinked(request, wasActive));
    }
    // The transfers of an endpoint must start in the order of the requests.
    return yield* FiberMap.run(
      transfers,
      request.sequence,
      Effect.flatMap(device.submit(request), (outcome) =>
        writer.writeAll(encodeSubmitted(request, outcome)),
      ),
      { startImmediately: true },
    );
  });
  return yield* Effect.forever(serve, { disableYield: true });
}, Effect.scoped);
