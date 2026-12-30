import { Effect } from "effect";

import type { Listener } from "./claims.ts";

type Result = PromiseWithResolvers<USBInTransferResult>;

export const silent: Listener = { onBusy: Effect.void, onFree: Effect.void };

export const bytes = (...values: ReadonlyArray<number>): Uint8Array<ArrayBuffer> =>
  Uint8Array.from(values);

const ENDPOINTS: Array<USBEndpoint> = [
  { direction: "in", endpointNumber: 1, packetSize: 4, type: "bulk" },
  { direction: "out", endpointNumber: 1, packetSize: 4, type: "bulk" },
];

/** A device with one interface that records what the page does with it. */
export class FakeDevice {
  readonly calls: Array<string> = [];
  /** The reads that did not finish yet. */
  readonly reads: Array<Result> = [];
  /** How the next writes end. The others end without a failure. */
  readonly writeStatuses: Array<USBTransferStatus> = [];
  /** The next claims fail with these errors. */
  readonly refusals: Array<DOMException> = [];
  readonly configurations = [{ configurationValue: 1 }, { configurationValue: 2 }];
  configuration = {
    configurationValue: 1,
    interfaces: [
      {
        alternate: { alternateSetting: 0, endpoints: ENDPOINTS },
        alternates: [{ alternateSetting: 0, endpoints: ENDPOINTS }],
        claimed: false,
        interfaceNumber: 0,
      },
    ],
  };

  async open(): Promise<void> {
    this.calls.push("open");
  }

  async close(): Promise<void> {
    this.calls.push("close");
  }

  async claimInterface(interfaceNumber: number): Promise<void> {
    const refusal = this.refusals.shift();
    this.calls.push(refusal === undefined ? `claim ${interfaceNumber}` : "refuse");
    if (refusal !== undefined) {
      throw refusal;
    }
  }

  async releaseInterface(interfaceNumber: number): Promise<void> {
    this.calls.push(`release ${interfaceNumber}`);
  }

  async selectConfiguration(value: number): Promise<void> {
    this.calls.push(`configure ${value}`);
  }

  async selectAlternateInterface(interfaceNumber: number, value: number): Promise<void> {
    this.calls.push(`alternate ${interfaceNumber} ${value}`);
    for (const { alternate } of this.configuration.interfaces) {
      alternate.alternateSetting = value;
    }
  }

  async clearHalt(direction: USBDirection, endpoint: number): Promise<void> {
    this.calls.push(`clear ${direction} ${endpoint}`);
  }

  async controlTransferIn(
    setup: USBControlTransferParameters,
    length: number,
  ): Promise<USBInTransferResult> {
    this.calls.push(`control in ${setup.requestType} ${setup.recipient} ${length}`);
    return { data: new DataView(new ArrayBuffer(length)), status: "ok" };
  }

  async controlTransferOut(
    setup: USBControlTransferParameters,
    data: Uint8Array,
  ): Promise<USBOutTransferResult> {
    this.calls.push(`control out ${setup.requestType} ${setup.recipient} ${data.byteLength}`);
    return { bytesWritten: data.byteLength, status: "stall" };
  }

  async transferIn(endpoint: number, length: number): Promise<USBInTransferResult> {
    this.calls.push(`in ${endpoint} ${length}`);
    const read: Result = Promise.withResolvers();
    this.reads.push(read);
    return read.promise;
  }

  async transferOut(endpoint: number, data: Uint8Array): Promise<USBOutTransferResult> {
    this.calls.push(`out ${endpoint} ${data.byteLength}`);
    return { bytesWritten: data.byteLength, status: this.writeStatuses.shift() ?? "ok" };
  }

  /** Finishes the oldest read. */
  receive(...values: ReadonlyArray<number>): void {
    this.reads.shift()?.resolve({ data: new DataView(bytes(...values).buffer), status: "ok" });
  }
}
