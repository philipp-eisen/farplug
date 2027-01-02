import { env } from "cloudflare:workers";
import { Effect, Schema } from "effect";
import { Digest } from "effect/crypto";
import { Base64Url } from "effect/encoding";
import { HttpClient, HttpClientRequest, HttpClientResponse } from "effect/http";

import { Refusal } from "./domain.ts";

const Account = Schema.Struct({ id: Schema.Int, login: Schema.String });
const Token = Schema.Struct({ access_token: Schema.String });

/** Where the browser goes to sign in. It asks for no permission, so GitHub shows only public data. */
export const signInUrl = Effect.fnUntraced(function* (attempt: {
  readonly callback: string;
  readonly state: string;
  readonly verifier: string;
}) {
  const digest = yield* Digest.Digest;
  const challenge = yield* digest.digest(Digest.sha256, new TextEncoder().encode(attempt.verifier));
  const url = new URL("https://github.com/login/oauth/authorize");
  url.search = new URLSearchParams({
    client_id: env.GITHUB_CLIENT_ID,
    code_challenge: Base64Url.encode(challenge),
    code_challenge_method: "S256",
    redirect_uri: attempt.callback,
    state: attempt.state,
  }).toString();
  return url.href;
});

/** Finds out who signed in. We do not keep the access to GitHub. */
export const accountOf = Effect.fnUntraced(
  function* (answer: {
    readonly callback: string;
    readonly code: string;
    readonly verifier: string;
  }) {
    const client = yield* Effect.map(HttpClient.HttpClient, HttpClient.filterStatusOk);
    const { access_token: accessToken } = yield* HttpClientRequest.post(
      "https://github.com/login/oauth/access_token",
    ).pipe(
      HttpClientRequest.acceptJson,
      HttpClientRequest.bodyUrlParams({
        client_id: env.GITHUB_CLIENT_ID,
        client_secret: env.GITHUB_CLIENT_SECRET,
        code: answer.code,
        code_verifier: answer.verifier,
        redirect_uri: answer.callback,
      }),
      client.execute,
      // GitHub answers a wrong code with status 200 and no token.
      Effect.flatMap(HttpClientResponse.schemaBodyJson(Token)),
    );
    return yield* HttpClientRequest.get("https://api.github.com/user").pipe(
      HttpClientRequest.acceptJson,
      HttpClientRequest.bearerToken(accessToken),
      // GitHub refuses requests without it.
      HttpClientRequest.setHeader("user-agent", "yoinkport"),
      client.execute,
      Effect.flatMap(HttpClientResponse.schemaBodyJson(Account)),
    );
  },
  Effect.tapError((error) => Effect.logWarning(error)),
  Effect.mapError(() => Refusal.make({ reason: "SignInFailed" })),
);
