//! System tray icon badge, live machine count, resource tooltip/menu, and compact detail window.

use crate::config::ServiceId;
use crate::machines::MachineOrigin;
use crate::state::{AppState, ServiceStatus, VmResources};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;
use tauri::image::Image;
use tauri::menu::{Menu, MenuBuilder, MenuItemBuilder};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder, Wry};

pub const TRAY_ICON_ID: &str = "colab-dashboard-tray";
pub const TRAY_DETAIL_WINDOW_LABEL: &str = "tray-detail";
pub const MAIN_WINDOW_LABEL: &str = "main";
pub const TRAY_CONFIRM_ACTION_EVENT: &str = "tray-confirm-action";

pub const MENU_ID_DETAILS: &str = "tray_details";
pub const MENU_ID_SHOW: &str = "show";
pub const MENU_ID_KILL_ALL: &str = "kill_all";
pub const MENU_ID_QUIT: &str = "quit";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrayDestructiveAction {
    KillAll,
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TrayConfirmRequest {
    pub action: TrayDestructiveAction,
}

fn confirmation_for(menu_id: &str) -> Option<TrayConfirmRequest> {
    let action = match menu_id {
        MENU_ID_KILL_ALL => TrayDestructiveAction::KillAll,
        MENU_ID_QUIT => TrayDestructiveAction::Quit,
        _ => return None,
    };
    Some(TrayConfirmRequest { action })
}

pub const APP_ICON_PNG_512: &[u8] = include_bytes!("../icons/icon.png");
pub const APP_ICON_PNG_128: &[u8] = include_bytes!("../icons/128x128.png");

#[derive(Debug, Clone, PartialEq)]
pub struct TrayMachineSummary {
    pub label: String,
    pub hardware: Option<String>,
    pub status: String,
    pub gpu_pct: Option<f64>,
    pub vram_used_gb: Option<f64>,
    pub vram_total_gb: Option<f64>,
    pub cpu_pct: Option<f64>,
    pub ram_used_gb: Option<f64>,
    pub ram_total_gb: Option<f64>,
    pub disk_used_gb: Option<f64>,
    pub disk_total_gb: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TraySummary {
    pub active_count: usize,
    pub balance_cu: Option<f64>,
    pub burn_rate_per_hour: Option<f64>,
    pub machines: Vec<TrayMachineSummary>,
    /// UI language is Turkish; part of the summary so a language change rebuilds the tray text.
    pub turkish: bool,
}

fn to_gb(gb: Option<f64>, mb: Option<f64>) -> Option<f64> {
    if let Some(v) = gb.filter(|x| x.is_finite() && *x >= 0.0) {
        return Some(v);
    }
    mb.filter(|x| x.is_finite() && *x >= 0.0).map(|x| x / 1024.0)
}

fn round1(v: Option<f64>) -> Option<f64> {
    v.filter(|x| x.is_finite()).map(|x| (x * 10.0).round() / 10.0)
}

/// Same names as the service cards and notifications, so the tray does not call the image
/// studio "FLUX" while the window calls it "Image Studio".
fn service_display_name(svc: ServiceId, turkish: bool) -> &'static str {
    crate::notifications::service_label(svc, turkish)
}

fn summary_from_vm_resources(
    label: String,
    status: String,
    res: Option<&VmResources>,
) -> TrayMachineSummary {
    let hardware = res
        .and_then(|r| r.gpu_model.as_deref().or(r.gpu_name.as_deref()))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    TrayMachineSummary {
        label,
        hardware,
        status,
        gpu_pct: None,
        vram_used_gb: round1(res.and_then(|r| to_gb(r.vram_used_gb, r.vram_used_mb))),
        vram_total_gb: round1(res.and_then(|r| to_gb(r.vram_total_gb, r.vram_total_mb))),
        cpu_pct: None,
        ram_used_gb: round1(res.and_then(|r| to_gb(r.ram_used_gb, r.ram_used_mb))),
        ram_total_gb: round1(res.and_then(|r| to_gb(r.ram_total_gb, r.ram_total_mb))),
        disk_used_gb: round1(res.and_then(|r| r.disk_used_gb)),
        disk_total_gb: round1(res.and_then(|r| r.disk_total_gb)),
    }
}

/// Collects a deduplicated snapshot of active machines and resource metrics for the tray UI.
pub async fn collect_tray_summary(state: &AppState) -> TraySummary {
    let services_map = state.services.read().await.clone();
    let usage = state.usage.read().await.clone();
    let active_account_id = state.active_account_id().await;
    let cached_machines: Vec<crate::machines::MachineInfo> = state
        .machines
        .lock()
        .await
        .last
        .iter()
        .filter(|m| m.account_id == active_account_id)
        .cloned()
        .collect();
    let turkish = state.config.read().await.language.trim().eq_ignore_ascii_case("tr");

    let mut entries: Vec<TrayMachineSummary> = Vec::new();
    let mut covered_services: HashSet<ServiceId> = HashSet::new();

    for m in &cached_machines {
        let mut svc_res: Option<&VmResources> = None;
        let mut status = "running".to_string();
        if let Some(svc) = m.service {
            covered_services.insert(svc);
            if let Some(rt) = services_map.get(&svc) {
                svc_res = rt.resources.as_ref();
                status = match rt.status {
                    ServiceStatus::Running => "running",
                    ServiceStatus::Starting => "starting",
                    ServiceStatus::Stopping => "stopping",
                    ServiceStatus::Error => "error",
                    ServiceStatus::Sleeping => "running",
                }
                .to_string();
            }
        }

        let label = match (m.service, m.name.as_deref(), m.origin) {
            (Some(svc), _, _) => service_display_name(svc, turkish).to_string(),
            (None, Some(name), _) if !name.trim().is_empty() => name.trim().to_string(),
            (None, _, MachineOrigin::External) => {
                if turkish { "Harici notebook" } else { "External notebook" }.to_string()
            }
            _ => m.id.clone(),
        };

        let gpu = m.load.as_ref().and_then(|l| l.gpus.first());
        let hardware = gpu
            .and_then(|g| g.name.clone())
            .or_else(|| m.hardware.clone())
            .or_else(|| {
                svc_res
                    .and_then(|r| r.gpu_model.as_deref().or(r.gpu_name.as_deref()))
                    .map(|s| s.to_string())
            })
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let vram_used_gb = round1(
            gpu.and_then(|g| to_gb(None, g.mem_used_mb))
                .or_else(|| svc_res.and_then(|r| to_gb(r.vram_used_gb, r.vram_used_mb))),
        );
        let vram_total_gb = round1(
            gpu.and_then(|g| to_gb(None, g.mem_total_mb))
                .or_else(|| svc_res.and_then(|r| to_gb(r.vram_total_gb, r.vram_total_mb))),
        );
        let ram_used_gb = round1(
            m.load
                .as_ref()
                .and_then(|l| l.ram_used_gb)
                .or_else(|| svc_res.and_then(|r| to_gb(r.ram_used_gb, r.ram_used_mb))),
        );
        let ram_total_gb = round1(
            m.load
                .as_ref()
                .and_then(|l| l.ram_total_gb)
                .or_else(|| svc_res.and_then(|r| to_gb(r.ram_total_gb, r.ram_total_mb))),
        );
        let disk_used_gb = round1(
            m.load
                .as_ref()
                .and_then(|l| l.disk_used_gb)
                .or_else(|| svc_res.and_then(|r| r.disk_used_gb)),
        );
        let disk_total_gb = round1(
            m.load
                .as_ref()
                .and_then(|l| l.disk_total_gb)
                .or_else(|| svc_res.and_then(|r| r.disk_total_gb)),
        );

        entries.push(TrayMachineSummary {
            label,
            hardware,
            status,
            gpu_pct: round1(gpu.and_then(|g| g.util_pct)),
            vram_used_gb,
            vram_total_gb,
            cpu_pct: round1(m.load.as_ref().and_then(|l| l.cpu_pct)),
            ram_used_gb,
            ram_total_gb,
            disk_used_gb,
            disk_total_gb,
        });
    }

    // Add any Dashboard service currently running/starting/stopping that isn't in `cached_machines` yet.
    for svc in ServiceId::all() {
        if covered_services.contains(&svc) {
            continue;
        }
        if let Some(rt) = services_map.get(&svc) {
            if matches!(
                rt.status,
                ServiceStatus::Running | ServiceStatus::Starting | ServiceStatus::Stopping
            ) {
                let status = match rt.status {
                    ServiceStatus::Running => "running",
                    ServiceStatus::Starting => "starting",
                    ServiceStatus::Stopping => "stopping",
                    _ => "running",
                }
                .to_string();
                entries.push(summary_from_vm_resources(
                    service_display_name(svc, turkish).to_string(),
                    status,
                    rt.resources.as_ref(),
                ));
            }
        }
    }

    let active_count = entries.len().max(usage.active_assignments as usize);

    TraySummary {
        active_count,
        balance_cu: round1(usage.balance_cu),
        burn_rate_per_hour: round1(usage.usage_rate_per_hour),
        machines: entries,
        turkish,
    }
}

fn status_label(status: &str, turkish: bool) -> String {
    match (status, turkish) {
        ("starting", true) => "başlıyor".to_string(),
        ("stopping", true) => "duruyor".to_string(),
        ("error", true) => "hata".to_string(),
        ("running", true) => "çalışıyor".to_string(),
        (other, _) => other.to_string(),
    }
}

pub fn format_machine_line(m: &TrayMachineSummary, turkish: bool) -> String {
    let mut head = m.label.clone();
    if let Some(ref hw) = m.hardware {
        head.push_str(&format!(" ({hw})"));
    }

    let mut parts: Vec<String> = Vec::new();
    if let Some(gpu) = m.gpu_pct {
        parts.push(format!("GPU {:.0}%", gpu));
    }
    if let (Some(used), Some(total)) = (m.vram_used_gb, m.vram_total_gb) {
        parts.push(format!("VRAM {:.1}/{:.0}GB", used, total));
    }
    if let (Some(used), Some(total)) = (m.ram_used_gb, m.ram_total_gb) {
        parts.push(format!("RAM {:.1}/{:.0}GB", used, total));
    }
    if let Some(cpu) = m.cpu_pct {
        parts.push(format!("CPU {:.0}%", cpu));
    }
    if parts.is_empty() && m.status != "running" {
        parts.push(status_label(&m.status, turkish));
    }

    if parts.is_empty() {
        format!("• {head}")
    } else {
        format!("• {head} — {}", parts.join(" · "))
    }
}

pub fn format_tooltip(summary: &TraySummary) -> String {
    let mut lines = Vec::new();
    if summary.turkish {
        lines.push(format!(
            "Colab Dashboard — {} aktif makine",
            summary.active_count
        ));
    } else {
        let count_word = if summary.active_count == 1 {
            "machine"
        } else {
            "machines"
        };
        lines.push(format!(
            "Colab Dashboard — {} active {}",
            summary.active_count, count_word
        ));
    }

    if let Some(cu) = summary.balance_cu {
        if let Some(rate) = summary.burn_rate_per_hour.filter(|r| *r > 0.0) {
            let per_hour = if summary.turkish { "sa" } else { "h" };
            lines.push(format!("CU: {:.1} (-{:.1}/{per_hour})", cu, rate));
        } else {
            lines.push(format!("CU: {:.1}", cu));
        }
    }

    for m in summary.machines.iter().take(4) {
        lines.push(format_machine_line(m, summary.turkish));
    }
    if summary.machines.len() > 4 {
        let extra = summary.machines.len() - 4;
        lines.push(if summary.turkish {
            format!("… +{extra} daha")
        } else {
            format!("… +{extra} more")
        });
    }

    lines.join("\n")
}

pub fn build_tray_menu(app: &AppHandle, summary: &TraySummary) -> tauri::Result<Menu<Wry>> {
    let mut builder = MenuBuilder::new(app);

    let tr = summary.turkish;
    let header_label = match (summary.active_count, tr) {
        (0, true) => "Aktif makine: 0 (boşta)".to_string(),
        (0, false) => "Active machines: 0 (idle)".to_string(),
        (n, true) => format!("Aktif makine: {n}"),
        (n, false) => format!("Active machines: {n}"),
    };
    let header_item = MenuItemBuilder::with_id("tray_header", header_label)
        .enabled(false)
        .build(app)?;
    builder = builder.item(&header_item);

    if let Some(cu) = summary.balance_cu {
        let cu_name = if tr { "CU bakiyesi" } else { "CU balance" };
        let cu_label = if let Some(rate) = summary.burn_rate_per_hour.filter(|r| *r > 0.0) {
            format!("{cu_name}: {:.1} (-{:.1}/h)", cu, rate)
        } else {
            format!("{cu_name}: {:.1}", cu)
        };
        let cu_item = MenuItemBuilder::with_id("tray_cu", cu_label)
            .enabled(false)
            .build(app)?;
        builder = builder.item(&cu_item);
    }

    for (idx, m) in summary.machines.iter().take(6).enumerate() {
        let item = MenuItemBuilder::with_id(format!("tray_vm_{idx}"), format_machine_line(m, tr))
            .enabled(false)
            .build(app)?;
        builder = builder.item(&item);
    }

    let (details_text, show_text, kill_text, quit_text) = if tr {
        ("Kaynak ayrıntıları…", "Paneli göster", "Tüm VM'leri durdur", "Çık")
    } else {
        ("Resource details…", "Show dashboard", "Stop all VMs", "Quit")
    };
    let details_item = MenuItemBuilder::with_id(MENU_ID_DETAILS, details_text).build(app)?;
    let show_item = MenuItemBuilder::with_id(MENU_ID_SHOW, show_text).build(app)?;
    let kill_item = MenuItemBuilder::with_id(MENU_ID_KILL_ALL, kill_text).build(app)?;
    let quit_item = MenuItemBuilder::with_id(MENU_ID_QUIT, quit_text).build(app)?;

    builder
        .separator()
        .item(&details_item)
        .item(&show_item)
        .item(&kill_item)
        .separator()
        .item(&quit_item)
        .build()
}

/// Localized title of the tray Resource Details window.
pub fn detail_window_title(turkish: bool) -> &'static str {
    if turkish {
        "Colab Dashboard — Kaynak Detayları"
    } else {
        "Colab Dashboard — Resource Details"
    }
}

/// Shows, unminimizes, and focuses the main dashboard window if it exists.
pub fn show_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
}

/// Shows/focuses the main window and dispatches a confirmation request to it.
/// If the main window or frontend listener is absent, nothing destructive executes.
pub fn dispatch_tray_confirm_to_main(app: &AppHandle, req: &TrayConfirmRequest) {
    show_main_window(app);
    let _ = app.emit_to(MAIN_WINDOW_LABEL, TRAY_CONFIRM_ACTION_EVENT, req);
}

pub fn handle_tray_menu_event(app: &AppHandle, menu_id: &str) {
    match menu_id {
        MENU_ID_DETAILS => open_or_focus_detail_window(app),
        MENU_ID_SHOW => show_main_window(app),
        _ => {
            if let Some(request) = confirmation_for(menu_id) {
                dispatch_tray_confirm_to_main(app, &request);
            }
        }
    }
}

/// Notify on failed dashboard shutdown even if the user has hidden the window again.
pub async fn stop_all_with_notification(state: &Arc<AppState>) -> Result<(), String> {
    let result = crate::colab::kill_all_vms(state).await;
    if let Err(e) = &result {
        state
            .push_log(
                None,
                crate::state::LogLevel::Error,
                format!("Dashboard Kill All VMs failed: {e}"),
            )
            .await;
        crate::notifications::send_system_notification(
            state,
            crate::notifications::NotificationEvent::KillAllFailed { reason: e.clone() },
        )
        .await;
    }
    result
}

/// Opens or focuses the compact Resource Details window triggered from the system tray.
pub fn open_or_focus_detail_window(app: &AppHandle) {
    let turkish = app
        .try_state::<Arc<AppState>>()
        .and_then(|st| {
            st.config
                .try_read()
                .ok()
                .map(|c| c.language.trim().eq_ignore_ascii_case("tr"))
        })
        .unwrap_or(false);
    let title = detail_window_title(turkish);
    if let Some(win) = app.get_webview_window(TRAY_DETAIL_WINDOW_LABEL) {
        let _ = win.set_title(title);
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
        let _ = app.emit_to(TRAY_DETAIL_WINDOW_LABEL, "tray-detail-refresh", ());
        return;
    }

    let builder = WebviewWindowBuilder::new(
        app,
        TRAY_DETAIL_WINDOW_LABEL,
        WebviewUrl::App("index.html#/tray-detail".into()),
    )
    .title(title)
    .inner_size(440.0, 560.0)
    .min_inner_size(360.0, 400.0)
    .resizable(true)
    .focused(true);

    if let Ok(win) = builder.build() {
        if let Ok(icon) = Image::from_bytes(APP_ICON_PNG_512) {
            let _ = win.set_icon(icon);
        }
        let _ = win.show();
        let _ = win.set_focus();
    }
}

/// 5x7 crisp bitmap font glyphs for digits `0`-`9` and `+`.
fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        '0' => [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111,
        ],
        '3' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b00001, 0b10001, 0b01110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100,
        ],
        '+' => [
            0b00000, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0b00000,
        ],
        _ => [0; 7],
    }
}

fn blend_pixel(buf: &mut [u8], width: u32, height: u32, x: i32, y: i32, color: [u8; 4]) {
    if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
        return;
    }
    let idx = ((y as u32 * width + x as u32) * 4) as usize;
    let alpha = color[3] as f32 / 255.0;
    let inv = 1.0 - alpha;
    buf[idx] = (color[0] as f32 * alpha + buf[idx] as f32 * inv).round() as u8;
    buf[idx + 1] = (color[1] as f32 * alpha + buf[idx + 1] as f32 * inv).round() as u8;
    buf[idx + 2] = (color[2] as f32 * alpha + buf[idx + 2] as f32 * inv).round() as u8;
    buf[idx + 3] = ((color[3] as f32 + buf[idx + 3] as f32 * inv).min(255.0)).round() as u8;
}

/// Renders the app icon with a high-contrast numeric badge showing the active machine count.
pub fn render_badged_tray_icon(base_png: &[u8], count: usize) -> Option<Image<'static>> {
    let base = Image::from_bytes(base_png).ok()?;
    let width = base.width();
    let height = base.height();
    let mut rgba = base.rgba().to_vec();

    let text = if count > 9 {
        "9+".to_string()
    } else {
        count.to_string()
    };

    // High-contrast emerald badge when active, slate badge when 0 so the count is always readable.
    let fill_color: [u8; 4] = if count > 0 {
        [16, 185, 129, 255] // #10b981
    } else {
        [71, 85, 105, 245] // #475569
    };
    let border_color: [u8; 4] = [15, 23, 42, 255]; // #0f172a
    let text_color: [u8; 4] = [255, 255, 255, 255];

    let is_wide = text.len() > 1;
    let badge_h = ((height as f32) * 0.54).round() as i32;
    let badge_w = if is_wide {
        ((width as f32) * 0.68).round() as i32
    } else {
        badge_h
    };
    let x0 = width as i32 - badge_w - 2;
    let y0 = height as i32 - badge_h - 2;
    let radius = badge_h as f32 / 2.0;
    let border_px = (badge_h as f32 * 0.08).max(3.0);

    // Draw rounded pill badge with dark outer border for crisp separation on dark/light panels.
    for py in y0..(y0 + badge_h) {
        for px in x0..(x0 + badge_w) {
            let cx = (px as f32 + 0.5).clamp(x0 as f32 + radius, (x0 + badge_w) as f32 - radius);
            let cy = y0 as f32 + radius;
            let dx = (px as f32 + 0.5) - cx;
            let dy = (py as f32 + 0.5) - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist <= radius {
                let color = if dist > radius - border_px {
                    border_color
                } else {
                    fill_color
                };
                blend_pixel(&mut rgba, width, height, px, py, color);
            }
        }
    }

    // Draw bold bitmap digits centered inside the badge.
    let chars: Vec<char> = text.chars().collect();
    let scale = if is_wide {
        (badge_h / 12).max(2)
    } else {
        (badge_h / 10).max(2)
    };
    let char_w = 5 * scale;
    let char_h = 7 * scale;
    let gap = scale;
    let total_w = chars.len() as i32 * char_w + (chars.len().saturating_sub(1) as i32) * gap;
    let start_x = x0 + (badge_w - total_w) / 2;
    let start_y = y0 + (badge_h - char_h) / 2;

    for (ci, ch) in chars.iter().enumerate() {
        let glyph = glyph_5x7(*ch);
        let gx0 = start_x + ci as i32 * (char_w + gap);
        for (row_idx, row_bits) in glyph.iter().enumerate() {
            for col_idx in 0..5 {
                if (row_bits >> (4 - col_idx)) & 1 == 1 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            blend_pixel(
                                &mut rgba,
                                width,
                                height,
                                gx0 + col_idx * scale + sx,
                                start_y + row_idx as i32 * scale + sy,
                                text_color,
                            );
                        }
                    }
                }
            }
        }
    }

    Some(Image::new_owned(rgba, width, height))
}

pub fn apply_tray_summary(app: &AppHandle, summary: &TraySummary) {
    let Some(tray) = app.tray_by_id(TRAY_ICON_ID) else {
        return;
    };

    if let Some(icon) = render_badged_tray_icon(APP_ICON_PNG_128, summary.active_count) {
        let _ = tray.set_icon(Some(icon));
    }
    let _ = tray.set_title(Some(format!("{}", summary.active_count)));
    let _ = tray.set_tooltip(Some(format_tooltip(summary)));
    if let Ok(menu) = build_tray_menu(app, summary) {
        let _ = tray.set_menu(Some(menu));
    }
}

/// Spawns a lightweight background loop that keeps the system tray badge, tooltip, and menu
/// synced with the live machine count and resource usage.
pub fn spawn_tray_sync_loop(app: AppHandle, state: Arc<AppState>) {
    tauri::async_runtime::spawn(async move {
        let mut last_summary: Option<TraySummary> = None;
        let mut interval = tokio::time::interval(Duration::from_secs(3));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            interval.tick().await;
            let summary = collect_tray_summary(&state).await;
            if last_summary.as_ref() != Some(&summary) {
                apply_tray_summary(&app, &summary);
                last_summary = Some(summary);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destructive_menu_actions_always_request_explicit_confirmation() {
        for (id, action) in [(MENU_ID_KILL_ALL, "kill_all"), (MENU_ID_QUIT, "quit")] {
            let request = confirmation_for(id).unwrap();
            assert_eq!(serde_json::to_value(request).unwrap(), serde_json::json!({"action": action}));
        }
        for id in [MENU_ID_SHOW, MENU_ID_DETAILS, "unknown"] {
            assert!(confirmation_for(id).is_none());
        }
    }

    #[test]
    fn detail_window_title_is_localized() {
        assert_eq!(detail_window_title(false), "Colab Dashboard — Resource Details");
        assert_eq!(detail_window_title(true), "Colab Dashboard — Kaynak Detayları");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn tray_kill_all_failure_sends_a_localized_notification() {
        use crate::test_support::{MockColabPathGuard, COLAB_PATH_LOCK};
        let _path_guard = COLAB_PATH_LOCK.lock().await;
        let _mock = MockColabPathGuard::new(
            r#"#!/usr/bin/env python3
import sys
cmd = sys.argv[1] if len(sys.argv) > 1 else ""
if cmd == "sessions":
    print("[colabdash-flux] gpu-l4-s-abc | Hardware: L4 | Shape: Standard | Variant: GPU")
elif cmd == "stop":
    print("[colab] Error: HTTP 503 Service Unavailable", file=sys.stderr)
    sys.exit(1)
sys.exit(0)
"#,
        );
        let state = AppState::new(AppConfig {
            notifications_enabled: true,
            language: "tr".to_string(),
            ..AppConfig::default()
        });
        stop_all_with_notification(&state).await.unwrap_err();
        let sent = state.sent_notifications();
        assert_eq!(sent.len(), 1, "failed Kill All must notify: {sent:?}");
        assert_eq!(sent[0].title, "Tüm VM'ler Durdurulamadı");
        assert_eq!(sent[0].urgency, crate::notifications::NotificationUrgency::Critical);
        assert!(state
            .logs
            .read()
            .await
            .iter()
            .any(|l| l.message.contains("Dashboard Kill All VMs failed")));
    }
    use crate::config::AppConfig;
    use crate::machines::{GpuLoad, MachineInfo, MachineLoad};
    use chrono::Utc;

    #[test]
    fn badged_tray_icon_renders_distinct_counts() {
        let base = Image::from_bytes(APP_ICON_PNG_128).expect("decode base png");
        let img0 = render_badged_tray_icon(APP_ICON_PNG_128, 0).expect("render 0");
        let img2 = render_badged_tray_icon(APP_ICON_PNG_128, 2).expect("render 2");
        let img12 = render_badged_tray_icon(APP_ICON_PNG_128, 12).expect("render 9+");

        assert_eq!(img0.width(), base.width());
        assert_eq!(img0.height(), base.height());
        assert_ne!(img0.rgba(), base.rgba());
        assert_ne!(img2.rgba(), img0.rgba());
        assert_ne!(img12.rgba(), img2.rgba());
    }

    #[test]
    fn tooltip_and_status_are_localized_to_turkish() {
        let m = TrayMachineSummary {
            label: "FLUX".to_string(),
            hardware: None,
            status: "starting".to_string(),
            gpu_pct: None,
            vram_used_gb: None,
            vram_total_gb: None,
            cpu_pct: None,
            ram_used_gb: None,
            ram_total_gb: None,
            disk_used_gb: None,
            disk_total_gb: None,
        };
        assert_eq!(format_machine_line(&m, true), "• FLUX — başlıyor");
        assert_eq!(format_machine_line(&m, false), "• FLUX — starting");
        let summary = TraySummary {
            active_count: 1,
            balance_cu: None,
            burn_rate_per_hour: None,
            machines: vec![m],
            turkish: true,
        };
        assert!(format_tooltip(&summary).starts_with("Colab Dashboard — 1 aktif makine"));

        // The burn rate uses the Turkish hour unit, like the app's "CU/sa".
        let burning = TraySummary {
            active_count: 1,
            balance_cu: Some(84.2),
            burn_rate_per_hour: Some(11.7),
            machines: vec![],
            turkish: true,
        };
        assert!(format_tooltip(&burning).contains("CU: 84.2 (-11.7/sa)"));
    }

    #[test]
    fn tray_names_services_like_the_cards_and_notifications() {
        assert_eq!(service_display_name(ServiceId::Flux, true), "Görsel Stüdyosu");
        assert_eq!(service_display_name(ServiceId::Flux, false), "Image Studio");
        assert_eq!(service_display_name(ServiceId::QwenVl, false), "Chat & Vision");
        assert_eq!(service_display_name(ServiceId::TtsTr, true), "Türkçe TTS");
        assert_eq!(service_display_name(ServiceId::Blender, false), "Blender 3D");
    }

    #[test]
    fn tooltip_and_machine_line_include_resources() {
        let summary = TraySummary {
            active_count: 2,
            balance_cu: Some(84.2),
            burn_rate_per_hour: Some(11.7),
            machines: vec![TrayMachineSummary {
                label: "Qwen VL".to_string(),
                hardware: Some("A100".to_string()),
                status: "running".to_string(),
                gpu_pct: Some(42.0),
                vram_used_gb: Some(18.2),
                vram_total_gb: Some(40.0),
                cpu_pct: Some(15.0),
                ram_used_gb: Some(12.1),
                ram_total_gb: Some(83.5),
                disk_used_gb: Some(30.0),
                disk_total_gb: Some(200.0),
            }],
            turkish: false,
        };

        let tooltip = format_tooltip(&summary);
        assert!(tooltip.contains("2 active machines"));
        assert!(tooltip.contains("CU: 84.2 (-11.7/h)"));
        assert!(tooltip.contains("Qwen VL (A100)"));
        assert!(tooltip.contains("GPU 42%"));
        assert!(tooltip.contains("VRAM 18.2/40GB"));
        assert!(tooltip.contains("RAM 12.1/84GB"));
    }

    #[tokio::test]
    async fn collect_tray_summary_deduplicates_services_and_machines() {
        let state = AppState::new(AppConfig {
            language: "en".to_string(),
            ..AppConfig::default()
        });
        {
            let mut svcs = state.services.write().await;
            if let Some(rt) = svcs.get_mut(&ServiceId::QwenVl) {
                rt.status = ServiceStatus::Running;
                rt.resources = Some(VmResources {
                    gpu_model: Some("A100".to_string()),
                    vram_used_gb: Some(10.0),
                    vram_total_gb: Some(40.0),
                    ..Default::default()
                });
            }
            if let Some(rt) = svcs.get_mut(&ServiceId::Flux) {
                rt.status = ServiceStatus::Starting;
            }
        }
        {
            let mut mc = state.machines.lock().await;
            mc.last = vec![
                MachineInfo {
                    id: "ep-1".to_string(),
                    account_id: None,
                    name: Some("colabdash-qwen-vl".to_string()),
                    endpoint: Some("ep-1".to_string()),
                    hardware: Some("A100".to_string()),
                    shape: None,
                    variant: None,
                    origin: MachineOrigin::Dashboard,
                    service: Some(ServiceId::QwenVl),
                    first_seen_at: Utc::now(),
                    can_stop: true,
                    load: Some(MachineLoad {
                        gpus: vec![GpuLoad {
                            name: Some("A100".to_string()),
                            util_pct: Some(55.0),
                            mem_used_mb: Some(16384.0),
                            mem_total_mb: Some(40960.0),
                            temp_c: Some(61.0),
                            power_w: None,
                        }],
                        cpu_pct: Some(20.0),
                        cpu_cores: Some(12),
                        load_avg_1m: None,
                        ram_used_gb: Some(14.5),
                        ram_total_gb: Some(83.5),
                        disk_used_gb: Some(40.0),
                        disk_total_gb: Some(200.0),
                        uptime_secs: Some(300.0),
                        sampled_at: Some(Utc::now()),
                        error: None,
                    }),
                },
                MachineInfo {
                    id: "ep-ext".to_string(),
                    account_id: None,
                    name: None,
                    endpoint: Some("ep-ext".to_string()),
                    hardware: Some("T4".to_string()),
                    shape: None,
                    variant: None,
                    origin: MachineOrigin::External,
                    service: None,
                    first_seen_at: Utc::now(),
                    can_stop: true,
                    load: None,
                },
                MachineInfo {
                    id: "ep-other-account".to_string(),
                    account_id: Some("acc_other".to_string()),
                    name: Some("other".to_string()),
                    endpoint: Some("ep-other-account".to_string()),
                    hardware: Some("L4".to_string()),
                    shape: None,
                    variant: None,
                    origin: MachineOrigin::Cli,
                    service: None,
                    first_seen_at: Utc::now(),
                    can_stop: true,
                    load: None,
                },
            ];
        }

        let summary = collect_tray_summary(&state).await;
        // ep-1 (QwenVl) + ep-ext (External) + Flux (Starting, not yet in machines.last) = 3;
        // ep-other-account is filtered out because this state's active account is legacy None.
        assert_eq!(summary.active_count, 3);
        assert_eq!(summary.machines.len(), 3);
        assert_eq!(summary.machines[0].label, "Chat & Vision");
        assert_eq!(summary.machines[0].gpu_pct, Some(55.0));
        assert_eq!(summary.machines[0].vram_used_gb, Some(16.0));
        assert_eq!(summary.machines[1].label, "External notebook");
        assert_eq!(summary.machines[2].label, "Image Studio");
    }
}
