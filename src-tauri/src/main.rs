#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let mut all = std::env::args();
    let argv0 = all.next();
    let args: Vec<String> = all.collect();

    // Blender CLI (`colab-blender ...` / `colab-dashboard blender ...`). Runs before the
    // status CLI, `--mcp` and Tauri / the single-instance lock; it never loads or writes the
    // app config. It must precede `status_cli` so `colab-blender status` is not claimed by
    // `colab-dashboard status`.
    let argv0_env = std::env::var("ARGV0").ok();
    if let Some(rest) = colab_dashboard_lib::blender_cli::dispatch_args(
        argv0.as_deref(),
        argv0_env.as_deref(),
        &args,
    ) {
        colab_dashboard_lib::blender_cli::attach_parent_console();
        std::process::exit(colab_dashboard_lib::blender_cli::run(rest));
    }

    // Terminal status CLI (`colab-dashboard status` / `watch`).
    if let Some(rest) = colab_dashboard_lib::status_cli::dispatch_args(&args) {
        std::process::exit(colab_dashboard_lib::status_cli::run(rest));
    }

    if args.iter().any(|a| a == "--mcp") {
        let mut url_override: Option<String> = None;
        let mut port_override: Option<u16> = None;
        let mut api_key_override: Option<String> = None;

        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--url" if i + 1 < args.len() => {
                    url_override = Some(args[i + 1].clone());
                    i += 2;
                }
                "--port" if i + 1 < args.len() => {
                    if let Ok(p) = args[i + 1].parse::<u16>() {
                        if p > 0 {
                            port_override = Some(p);
                        }
                    }
                    i += 2;
                }
                "--api-key" if i + 1 < args.len() => {
                    api_key_override = Some(args[i + 1].clone());
                    i += 2;
                }
                _ => i += 1,
            }
        }

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("failed to start tokio runtime for MCP stdio bridge");
        rt.block_on(colab_dashboard_lib::mcp::run_stdio_bridge(
            url_override,
            port_override,
            api_key_override,
        ));
        return;
    }

    colab_dashboard_lib::run()
}
