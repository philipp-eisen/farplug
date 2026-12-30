import { EMPTY, type Outcome, Status } from "./usbip.ts";

const STATUS = { babble: Status.overflowed, ok: Status.ok, stall: Status.stalled } as const;

export const inputOutcome = ({ data, status }: USBInTransferResult): Outcome => {
  const bytes =
    data === undefined ? EMPTY : new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
  return { data: bytes, length: bytes.byteLength, status: STATUS[status] };
};

export const outputOutcome = ({ bytesWritten, status }: USBOutTransferResult): Outcome => ({
  data: EMPTY,
  length: bytesWritten,
  status: STATUS[status],
});
