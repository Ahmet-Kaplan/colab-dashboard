# Seed Data (Browser Preview and Tests)

The browser preview and component tests use deterministic in-memory fixtures in
`ui/src/api/insights.ts` and `ui/src/api/machines.ts`:

- **Jobs**: `train-gpu.log` (T4, running, 62 %, loss 0.6498, ETA ~31 min), `eval-sweep.log`
  (failed with `ValueError: expected 4 columns, got 3`), `data-prep.log` (stalled, silent 23 min).
- **Insights**: runway 9.5 h (critical), orphan browser T4 machine, stalled `data-prep.log`,
  failed `eval-sweep.log`; spend today 6.82 CU / 7d 31.4 / 30d 96.2; runs 3 ok / 1 failed (24 h);
  machine hours A100 3.0, CPU 9.0, T4 6.0.
- **Session history**: `train-gpu` and `eval-sweep` timelines with an error execution.
- **Ledger**: failed `service_start` (flux, A100 capacity unavailable) and succeeded `image` job.
- **Backup**: export returns a timestamped path under `~/.config/colab-dashboard/backups/`;
  import requires a non-empty path.

Unit tests use temporary directories (`std::env::temp_dir()`) and never touch the real config,
usage history, session history or ledger (`job_ledger::default_ledger_root()` is `None` under test).

## File center samples (CDX-2)

Mock/preview data used by `ui/src/api/files.ts`:

- Local `/tmp`: `dataset.csv` (20 KB), `model.bin` (1 MB).
- VM `workspace`: `output.png` (55 KB).
- Drive `models/`: `weights.safetensors` (2 MB).
- Default `file_targets`: `workspace/inputs`, `workspace/models`, `outputs`, `drive_folder: "colab-dashboard"`.
- Typical transfers: local→VM upload `inputs/model.bin`, VM→Drive save `colab-dashboard`, VM→local download `output.png`; transfer ledger rows use `kind: "transfer"` with `service: "qwen_vl"` and stages `preparing → uploading → finished`.
