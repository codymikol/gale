# Authentication lives outside gale; v1 has a loopback-only token stopgap

gale does not own authentication. In the long run, a separate service in front of gale (for example one backed by an existing IdP) proves who someone is, and gale only receives the resulting **Actor**. gale's own code past one middleware module sees nothing but that Actor, which it records on every control and change.

Until that service exists, v1 ships a deliberately small stopgap:

- gale binds only to a loopback address and refuses any other bind. Remote access goes through an SSH tunnel or a same-host reverse proxy that forwards to loopback.
- On first start gale writes a random token to `~/.gale/token` (mode 0600) and prints a login URL, `http://127.0.0.1:<port>/login?token=…`. Visiting it sets an `HttpOnly; SameSite=Strict` cookie holding a hash of the token. The cookie covers REST and both SSE streams, since `EventSource` cannot send custom headers.
- Every request must carry an allowed `Host` header, which defeats DNS rebinding. Every non-GET request must carry a matching `Origin`, which defeats CSRF.
- There is no session table and no rotate command. Deleting the token file and restarting gale rotates it.
- The middleware turns a valid cookie into the fixed Actor `operator`.

## Considered Options

- **Loopback with no auth.** Rejected: other local OS users could reach the port, and any web page could reach it through DNS rebinding or CSRF and then write a Secret or start Runs.
- **A bearer token in a header.** Rejected: `EventSource` cannot set headers, so the SSE streams could not be covered.
- **Build login methods and sessions into gale so IdPs plug in later.** Rejected: authentication is meant to live outside gale entirely, so gale should not grow an auth subsystem it will hand off.
- **Allow a non-loopback bind in v1, with or without gale's own TLS.** Rejected: gale speaks plain HTTP (ADR 0007), and a Secret Value travels in a request body.

## Consequences

- Replacing the stopgap means swapping one middleware module for one that trusts the Actor asserted by the auth service in front. Routes, streams and history do not change.
- Multi-user later is "different Actors plus authorisation checks". Nothing in v1 is keyed by owner.
- Losing the token file only means minting a new one. Anyone who can read `~/.gale/` can already read gale's database.
