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

## External endpoints (CDX-5)

- **Entity `ExternalEndpoint`** (inside the app configuration aggregate): identity `id` (slug, unique), `name` (unique, case-insensitive at the command boundary), `kind` (`openai` | `comfyui`), `base_url`, optional `model_id`, `api_key_ref` (reference to a secret, never the secret), `enabled`, optional `health_check_path`.
- **Invariants**: ids and names are unique; only http(s) URLs with a host are valid; an OpenAI endpoint that should appear in `/models` needs `model_id`; routing model ids are derived as `external:<id>/<model_id>` (prefix parsing splits on the first `/`); external endpoints are outside the Colab service/VM lifecycle and never trigger auto-wake.
- **Secrets**: `external:<id>` entries live in the secrets store and are removed when the endpoint is deleted or its key cleared; key values are never serialized into config, diagnostics, backups or status output.
