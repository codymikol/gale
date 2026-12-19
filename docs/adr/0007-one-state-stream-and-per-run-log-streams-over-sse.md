# One state stream and per-Run log streams, over SSE

The web app gets live updates over Server-Sent Events, never a WebSocket. Every control is an ordinary HTTP request. The app keeps exactly one state stream open, `GET /api/events`, which carries a full snapshot of every changed resource (`run`, `consumer`, `queue`, `secrets`, `status`) for the whole of gale. Logs are not on that stream. Each Run has its own log stream, `GET /api/runs/{id}/log`, which the app opens only while that Run's log view is on screen.

The reason for the split is the browser's limit on connections. gale is served over plain HTTP on localhost, and browsers speak HTTP/2 only over TLS, so the app runs on HTTP/1.1. That allows only 6 connections per origin, shared by every open stream and every REST call. A stream per Run or per Consumer would exhaust that limit with a handful of Runs. One state stream, plus a log stream or two, leaves room for everything else.

## Considered Options

- **WebSocket.** Rejected: traffic is almost entirely server to browser, and the commands fit plain POSTs. A WebSocket would need its own framing, reconnect and resume logic, which SSE gives for free through `Last-Event-ID`.
- **One stream per Run or per Consumer.** Rejected: it hits the 6-connection limit described above.
- **Multiplex logs onto the state stream, with subscribe and unsubscribe calls.** Rejected: it pushes the heaviest, burstiest traffic through the stream every view depends on, and it adds a subscription protocol. Log streams are needed only while someone is watching, so they suit a separate stream that is opened and closed with the view.

## Consequences

- Events are whole snapshots with a monotonic id, so missing or repeating one does no harm. gale keeps a small ring buffer of recent events for resuming, and sends `reset` when a client's `Last-Event-ID` is older than the buffer.
- A log stream merges a Run's sources (`output`, `report`, `pass`) into one stream of tagged raw lines, and resumes from a cursor. Server-side there is one tailer for each Run being watched, shared by its viewers, and nothing is tailed when nobody is watching.
- If gale is ever served over TLS with HTTP/2, the connection limit goes away. This design still works there, and nothing has to change.
