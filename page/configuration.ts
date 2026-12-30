import { Effect } from "effect";

import type { Claims } from "./claims.ts";
import { attempt, type UsbError } from "./usb.ts";

export interface Configuration {
  readonly configure: (value: number) => Effect.Effect<void, UsbError>;
  readonly selectAlternate: (
    interfaceNumber: number,
    alternate: number,
  ) => Effect.Effect<void, UsbError>;
}

/** Selects the endpoints of the device. `onReset` gets each interface whose endpoints start again. */
export const make = (
  device: USBDevice,
  { claim, releaseAll }: Claims,
  onReset: (usbInterface: USBInterface) => void,
): Configuration => {
  const interfaces = (): ReadonlyArray<USBInterface> => device.configuration?.interfaces ?? [];

  const selectAlternate = Effect.fnUntraced(function* (interfaceNumber: number, value: number) {
    yield* claim(interfaceNumber);
    yield* attempt(() => device.selectAlternateInterface(interfaceNumber, value));
    for (const usbInterface of interfaces()) {
      if (usbInterface.interfaceNumber === interfaceNumber) {
        onReset(usbInterface);
      }
    }
  });

  const configure = Effect.fnUntraced(function* (value: number) {
    // Zero removes the configuration, which the kernel does when a program lets go of the device.
    if (value === 0) {
      return;
    }
    if (value === device.configuration?.configurationValue) {
      for (const { alternate, interfaceNumber } of interfaces()) {
        if (alternate.alternateSetting !== 0) {
          yield* selectAlternate(interfaceNumber, 0);
        }
      }
      return;
    }
    yield* releaseAll;
    for (const usbInterface of interfaces()) {
      onReset(usbInterface);
    }
    yield* attempt(() => device.selectConfiguration(value));
  });

  return { configure, selectAlternate };
};
