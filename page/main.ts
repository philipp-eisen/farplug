import { BrowserRuntime, BrowserSocket } from "@effect/platform-browser";
import { Effect, FiberMap, Result, Schedule, Stream } from "effect";

import { lend } from "./lend.ts";
import { attempt, speedOf } from "./usb.ts";
import { deviceCard, element } from "./view.ts";

const RETRY_INTERVAL = "1 second";

const nameOf = ({ manufacturerName, productName }: USBDevice): string =>
  productName ?? manufacturerName ?? "USB device";

const socketUrl = (device: USBDevice): string => {
  const url = new URL(document.location.href);
  url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
  url.search = new URLSearchParams({ name: nameOf(device), speed: speedOf(device) }).toString();
  return url.href;
};

const share = Effect.fnUntraced(function* (device: USBDevice) {
  const card = yield* deviceCard(nameOf(device), device.vendorId);
  return yield* lend(socketUrl(device), device, {
    onBusy: card.show("busy"),
    onFree: card.show("shared"),
  }).pipe(
    Effect.tapError((error) => card.show(error._tag === "UsbError" ? "busy" : "offline")),
    Effect.tapError((error) => Effect.logWarning(error)),
    Effect.retry(Schedule.spaced(RETRY_INTERVAL)),
  );
}, Effect.scoped);

/** Every device that the person selected, also when it comes back after a disconnection. */
const devices = Stream.merge(
  Stream.fromEventListener(element("#choose", HTMLButtonElement), "click").pipe(
    Stream.mapEffect(() =>
      // The browser rejects when the person closes the list without a choice.
      Effect.result(attempt(() => navigator.usb.requestDevice({ filters: [] }))),
    ),
    Stream.filter(Result.isSuccess),
    Stream.map(({ success }) => success),
  ),
  Stream.fromEventListener<USBConnectionEvent>(navigator.usb, "connect").pipe(
    Stream.map(({ device }) => device),
  ),
);

const program = Effect.gen(function* () {
  if (!("usb" in navigator)) {
    document.body.dataset["browser"] = "unsupported";
    return;
  }
  const shares = yield* FiberMap.make<USBDevice>();
  const startAll = Stream.runForEach(devices, (device) =>
    FiberMap.run(shares, device, share(device), { onlyIfMissing: true }),
  );
  const stopAll = Stream.runForEach(
    Stream.fromEventListener<USBConnectionEvent>(navigator.usb, "disconnect"),
    ({ device }) => FiberMap.remove(shares, device),
  );
  yield* Effect.all([startAll, stopAll], { concurrency: "unbounded" });
}).pipe(Effect.scoped);

BrowserRuntime.runMain(Effect.provide(program, BrowserSocket.layerWebSocketConstructor));
