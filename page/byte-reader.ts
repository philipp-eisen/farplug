import { Effect } from "effect";

/** Reads a stream of bytes that arrives in pieces of any size. */
export interface ByteReader<E, R = never> {
  readonly take: (length: number) => Effect.Effect<Uint8Array<ArrayBuffer>, E, R>;
}

export const make = <E, R>(
  pull: Effect.Effect<ReadonlyArray<Uint8Array>, E, R>,
): ByteReader<E, R> => {
  let pieces: ReadonlyArray<Uint8Array> = [];
  let offset = 0;

  const take = Effect.fnUntraced(function* (length: number) {
    const taken = new Uint8Array(length);
    let filled = 0;
    while (filled < length) {
      const [piece] = pieces;
      if (piece === undefined) {
        pieces = yield* pull;
      } else {
        const part = piece.subarray(offset, offset + length - filled);
        taken.set(part, filled);
        filled += part.byteLength;
        offset += part.byteLength;
        if (offset === piece.byteLength) {
          pieces = pieces.slice(1);
          offset = 0;
        }
      }
    }
    return taken;
  });

  return { take };
};
