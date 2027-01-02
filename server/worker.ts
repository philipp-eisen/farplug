import { D1Client } from "@effect/sql-d1";
import { env } from "cloudflare:workers";
import { ByteSize, Layer, Scheduler } from "effect";
import { Digest, SecureRandom, Signature } from "effect/crypto";
import { FetchHttpClient, HttpRouter, HttpServerRequest } from "effect/http";

import { relay } from "./relay.ts";
import { routes } from "./routes.ts";

export { Relay } from "./relay.ts";

const services = Layer.mergeAll(
  D1Client.layer({ db: env.DB }),
  Digest.layerWebCrypto,
  Signature.layerWebCrypto,
  FetchHttpClient.layer,
  Layer.succeed(HttpServerRequest.MaxBodySize, ByteSize.kibibytes(16)),
  // A Worker cannot use timers before the first request.
  Layer.succeed(Scheduler.Scheduler, new Scheduler.MixedScheduler("sync")),
).pipe(Layer.provideMerge(SecureRandom.layerWebCrypto));

const { handler } = HttpRouter.toWebHandler(routes.pipe(Layer.provideMerge(services)), {
  // `protect` explains why.
  disableLogger: true,
});

// Cloudflare accepts only a default export.
export default {
  fetch: (request: Request, environment: Cloudflare.Env): Promise<Response> | Response =>
    relay(request, environment) ?? handler(request),
};
