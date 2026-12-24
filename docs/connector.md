# Notebook connector backend (CDX-4)

The notebook connector runs a small FastAPI agent inside a Google Colab notebook and exposes it
over HTTPS through Colab's proxy port, so the desktop app does not need an SSH tunnel or
`google-colab-cli` (useful on Windows without WSL). The existing CLI backend remains the default
(`backend = "cli"`); the connector is opt-in (`backend = "connector"`).

## Setup

1. Set the connector settings in `config.json`:
   - `backend`: `"connector"`
   - `connector_runtime_url`: the HTTPS URL printed by the notebook (Colab proxy)
   - `connector_notebook_url`: the notebook URL (kept separate from the runtime URL)
   - `connector_client_id`: the OAuth client id the Google ID token `aud` must equal
   - `connector_account_sub`: the linked Google account `sub`
   - `connector_jwks_url` (optional): defaults to Google's certs URL
2. Generate and open the notebook: IPC `export_connector_notebook()` writes a deterministic
   `colab_connector.ipynb` under the app config directory (`connector/`) and returns its
   `sha256`. The notebook embeds `runtime/connector/connector_server.py`, verifies its SHA-256
   and starts the agent.
3. Store the Google ID token in the secrets store via IPC `set_connector_id_token(token)` (stored
   under `connector_id_token`, never in `config.json`). The desktop verifies it against the JWKS
   before every request; invalid signature, wrong `aud`, expired token, wrong `sub` or wrong
   issuer are rejected before any network call to the connector.
4. Start the notebook cells, copy the printed runtime URL into `connector_runtime_url` and verify
   with `get_connector_status()` / a session listing. The connector `/health` must report the
   same `connector_sha` as `export_connector_notebook()`.

## First-version scope

- Single account only; multi-account and watchdog integration are a later wave.
- Service start/stop, workspace/outputs files and logs are implemented; existing provisioning
  and watchdog flows still use the CLI path unless connector support is wired for them.
- The connector server checks `Authorization: Bearer <Google ID token>` on every route except
  `/health`; set `CONNECTOR_CLIENT_ID` in the notebook to also validate tokens inside Colab.
- `connector_notebook_url` is stored separately from `connector_runtime_url`.

## Manual check on Windows without WSL

The connector flow is the path for a Windows machine without WSL, but it was only exercised with
local fake connector tests in this repository. On a clean Windows machine: install the app
without WSL, generate the notebook, run it in Colab, store a fresh ID token, set the config URLs
and confirm sessions/files/logs load. This manual smoke test is still required.

## Settings wizard and verification

- Settings → API now hosts the connector card: backend switch (`cli` / `connector`), runtime URL, separate notebook URL, OAuth client id, linked account `sub`, optional JWKS URL, write-only ID token save/clear, **Export notebook** and **Verify connection** actions.
- `verify_connector_connection` runs token/JWKS verification, `/health` fingerprint comparison and `/sessions` listing, returning `{ ok, connector_sha256, sessions }`. Save settings before verifying.
- Service start/stop dispatch through the connector backend: `start_service` calls `/services/start` and marks the runtime running with the selected model; `stop_service` calls `/services/stop` and resets the runtime to sleeping. Existing inference proxying/watchdog flows remain on the CLI path in this first version.
