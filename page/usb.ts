import { Effect, Schema } from "effect";

/** The largest packet of an interrupt endpoint in a full speed device. */
const FULL_SPEED_PACKET = 64;

export class UsbError extends Schema.TaggedError<UsbError, { readonly brand: unique symbol }>()(
  "UsbError",
  { cause: Schema.Defect() },
) {
  /** The browser never lends some types of interface, for example those of keyboards. */
  get isProtected(): boolean {
    return this.cause instanceof DOMException && this.cause.name === "SecurityError";
  }
}

export const attempt = <A>(run: () => Promise<A>): Effect.Effect<A, UsbError> =>
  Effect.tryPromise({ catch: (cause) => UsbError.make({ cause }), try: run });

const isHighSpeed = ({ endpoints }: USBAlternateInterface): boolean =>
  endpoints.some(
    ({ packetSize, type }) => type !== "isochronous" && packetSize > FULL_SPEED_PACKET,
  );

/** WebUSB does not tell the speed of a device, but its descriptors depend on it. */
export const speedOf = (device: USBDevice): "full" | "high" | "super" => {
  if (device.usbVersionMajor >= 3) {
    return "super";
  }
  const alternates = device.configurations
    .flatMap(({ interfaces }) => interfaces)
    .flatMap((usbInterface) => usbInterface.alternates);
  return alternates.some((alternate) => isHighSpeed(alternate)) ? "high" : "full";
};
