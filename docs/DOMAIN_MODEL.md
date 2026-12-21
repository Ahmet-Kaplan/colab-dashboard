# Domain Model

## Job ledger (CDX-1)

- **Aggregate root `JobRecord`**: `id`, `kind` (`service_start`, `service_stop`, `image`, …), `status`
  (`queued → running → succeeded | failed | cancelled | interrupted | needs_attention`), `service`,
  redacted `request`/`effective_params`, `stage`, `progress`, `error`, `retry_of`, `request_key` and
  an append-only list of `JobEvent { seq, ts, stage, message }`.
- **Invariants**: terminal statuses (`succeeded`, `failed`, `cancelled`) never accept new events or a
  second finish; `request_key` is unique per kind within 24 hours; jobs in `queued`/`running` at app
  start become `interrupted`; retention is 30 days / 1000 jobs.
- **Relations**: a retried job points at its predecessor through `retry_of`; a job may reference a
  `ServiceId`.

## Insights (derived, not stored)

- `MachineInsight` (uptime, idle time, estimated rate, cost, idle cost) and `AttentionItem`
  (`orphan`, `runway`, `idle`, `stalled`, `failed`) are computed on demand from machines, usage
  samples, session timelines and job logs; nothing is persisted.
- `Timeline` (one per session endpoint) comes from `colab` CLI history events: `session_created`,
  `execution` (code, outputs, error), `session_terminated`.
