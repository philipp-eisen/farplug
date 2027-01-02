import { D1Client } from "@effect/sql-d1";
import { env } from "cloudflare:workers";
import { Layer, Scheduler } from "effect";
import { Digest, SecureRandom, Signature } from "effect/crypto";
import { FetchHttpClient, HttpRouter } from "effect/http";

import { routes } from "./routes.ts";

const services = Layer.mergeAll(
  D1Client.layer({ db: env.DB }),
  Digest.layerWebCrypto,
  Signature.layerWebCrypto,
  FetchHttpClient.layer,
  // A Worker cannot use timers before the first request.
  Layer.succeed(Scheduler.Scheduler, new Scheduler.MixedScheduler("sync")),
).pipe(Layer.provideMerge(SecureRandom.layerWebCrypto));

const { handler } = HttpRouter.toWebHandler(routes.pipe(Layer.provideMerge(services)));

// Cloudflare accepts only a default export.
export default { fetch: (request: Request): Promise<Response> => handler(request) };
