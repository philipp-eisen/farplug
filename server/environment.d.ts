declare namespace Cloudflare {
  interface Env {
    readonly DB: D1Database;
    readonly GITHUB_CLIENT_ID: string;
    readonly GITHUB_CLIENT_SECRET: string;
    readonly RELAY: DurableObjectNamespace<import("./relay.ts").Relay>;
  }
}
