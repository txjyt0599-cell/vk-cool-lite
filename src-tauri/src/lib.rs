mod compositor;
mod pawnio;
mod startup;
mod telemetry;
mod usb_display;

use compositor::{decode_media_frames, detect_media_kind, DisplayConfig, FrameCompositor, MediaKind};
use parking_lot::Mutex;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};
use telemetry::{
    acquire_single_instance_mutex, bring_hwnd_to_foreground, is_elevated, relaunch_as_admin,
    release_single_instance_mutex, spawn_wake_event_listener, TelemetryCollector, TelemetrySnapshot,
};
use usb_display::{DeviceStatus, UsbDisplay};

#[derive(Debug, Clone, serde::Serialize)]
pub struct AppStateSnapshot {
    pub config: DisplayConfig,
    pub telemetry: TelemetrySnapshot,
    pub device: DeviceStatus,
    pub cached_frames: usize,
}

pub struct SharedEngine {
    pub config: Mutex<DisplayConfig>,
    pub telemetry: Mutex<TelemetrySnapshot>,
    pub device: Mutex<DeviceStatus>,
    pub compositor: Mutex<FrameCompositor>,
    pub config_dirty: AtomicBool,
    pub force_quit: AtomicBool,
}

fn config_file_path() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(base).join("VK-Cool-Lite").join("config.json")
}

fn load_persisted_config() -> DisplayConfig {
    let path = config_file_path();
    if let Ok(text) = std::fs::read_to_string(path) {
        if let Ok(mut cfg) = serde_json::from_str::<DisplayConfig>(&text) {
            if let Some(ref p) = cfg.media_path {
                if !std::path::Path::new(p).exists() {
                    cfg.media_kind = MediaKind::Builtin;
                    cfg.media_path = None;
                }
            }
            return cfg;
        }
    }
    DisplayConfig::default()
}

fn save_persisted_config(cfg: &DisplayConfig) {
    let path = config_file_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(cfg) {
        let _ = std::fs::write(path, json);
    }
}

impl SharedEngine {
    pub fn new() -> Self {
        let cfg = load_persisted_config();
        let mut collector = TelemetryCollector::new();
        let initial_telemetry = collector.sample();
        let compositor = FrameCompositor::new(&cfg.builtin_theme);
        Self {
            config: Mutex::new(cfg),
            telemetry: Mutex::new(initial_telemetry),
            device: Mutex::new(DeviceStatus {
                connected: false,
 sent_frames:0,
                device_name: "Vk-Copl-08".to_string(),
                resolution: "480x480".to_string(),
                error: Some("正在连接设备...".to_string()),
            }),
            compositor: Mutex::new(compositor),
            config_dirty: AtomicBool::new(true),
            force_quit: AtomicBool::new(false),
        }
    }
}

fn spawn_initial_media_restore(engine: Arc<SharedEngine>) {
    let cfg = engine.config.lock().clone();
    if cfg.media_kind == MediaKind::Builtin || cfg.media_path.is_none() {
        return;
    }
    std::thread::spawn(move || {
        if let Ok(decoded) = decode_media_frames(
            &cfg.media_kind,
            &cfg.builtin_theme,
            cfg.media_path.as_deref(),
            cfg.fps,
        ) {
            engine.compositor.lock().replace_media(decoded);
            engine.config_dirty.store(true, Ordering::Relaxed);
        }
    });
}

fn spawn_engine_loop(engine: Arc<SharedEngine>) {
    std::thread::spawn(move || {
        let mut collector = TelemetryCollector::new();
        let mut usb = UsbDisplay::new();
        let _ = usb.connect();
        *engine.device.lock() = usb.status();

 let mut last_telemetry = None;
        let mut last_reconnect = Instant::now();
        let mut last_static_sig = String::new();
 let mut frame = Vec::new();

        loop {
            if engine.force_quit.load(Ordering::Relaxed) {
                usb.disconnect();
                break;
            }

// Follow clock boundaries instead of accumulating the static loop sleep.
 let second = chrono::Utc::now().timestamp();
 if last_telemetry != Some(second){
                let snap = collector.sample();
                *engine.telemetry.lock() = snap;
 last_telemetry = Some(second);
            }

            let cfg = engine.config.lock().clone();
            if !cfg.pushing {
                std::thread::sleep(Duration::from_millis(120));
                continue;
            }

            if !usb.is_connected() {
                if last_reconnect.elapsed() >= Duration::from_secs(3) {
                    let _ = usb.connect();
                    *engine.device.lock() = usb.status();
                    last_reconnect = Instant::now();
                    engine.config_dirty.store(true, Ordering::Relaxed);
                }
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }

            let telem = engine.telemetry.lock().clone();
            let dirty = engine.config_dirty.swap(false, Ordering::Relaxed);
            let is_static_mode =
                cfg.fps == 0 || cfg.media_kind == MediaKind::Image || cfg.media_kind == MediaKind::Builtin;

            if is_static_mode {
                let sec_key = if cfg.media_kind == MediaKind::Builtin && cfg.show_clock {
                    telem.second
                } else {
                    0
                };
                let sig = format!(
                    "{}|{}|{}|{:?}|{}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{}|{}|{}|{:?}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{:?}",
                    telem.clock,
                    sec_key,
                    telem.date_str,
                    telem.cpu_temp,
                    telem.cpu_usage,
                    telem.cpu_power_w,
                    telem.cpu_freq_ghz,
                    telem.gpu_temp,
                    telem.gpu_usage,
                    telem.gpu_power_w,
                    telem.gpu_freq_mhz,
                    telem.ram_usage,
                    cfg.brightness,
                    cfg.swap_rb,
                    cfg.builtin_theme,
                    cfg.show_clock,
                    cfg.show_cpu_temp,
                    cfg.show_cpu_usage,
                    cfg.show_cpu_power,
                    cfg.show_cpu_freq,
                    cfg.show_gpu_temp,
                    cfg.show_gpu_usage,
                    cfg.show_gpu_power,
                    cfg.show_gpu_freq,
                    cfg.show_ram_usage,
 cfg.show_gpu_hotspot,
 telem.gpu_hotspot
                );
                if dirty || sig != last_static_sig {
                    engine.compositor.lock().render_panel(&cfg, &telem, false, usb.is_air(), &mut frame);
 if usb.push_frame(&frame).is_ok() {
 last_static_sig = sig;
 } else{ engine.config_dirty.store(true, Ordering::Relaxed); }
 *engine.device.lock() = usb.status();
                }
                std::thread::sleep(Duration::from_millis(180));
            } else {
                let frame_start = Instant::now();
                engine.compositor.lock().render_panel(&cfg, &telem, true, usb.is_air(), &mut frame);
 let _ = usb.push_frame(&frame);
                *engine.device.lock() = usb.status();

                let interval = Duration::from_secs_f64(1.0/ cfg.fps.clamp(10, if usb.is_air(){ 30 } else{ 60 }) as f64);
                let elapsed = frame_start.elapsed();
                if elapsed < interval {
                    std::thread::sleep(interval - elapsed);
                }
            }
        }
    });
}

#[tauri::command]
fn get_state(engine: tauri::State<'_, Arc<SharedEngine>>) -> AppStateSnapshot {
    AppStateSnapshot {
        config: engine.config.lock().clone(),
        telemetry: engine.telemetry.lock().clone(),
        device: engine.device.lock().clone(),
        cached_frames: engine.compositor.lock().frame_count(),
    }
}

#[tauri::command]
async fn apply_config(
    mut new_config: DisplayConfig,
    engine: tauri::State<'_, Arc<SharedEngine>>,
) -> Result<AppStateSnapshot, String> {
    if let Some(ref p) = new_config.media_path {
        if !p.trim().is_empty() {
            new_config.media_kind = detect_media_kind(p);
        } else {
            new_config.media_kind = MediaKind::Builtin;
            new_config.media_path = None;
        }
    } else {
        new_config.media_kind = MediaKind::Builtin;
    }

    let old_config = engine.config.lock().clone();
    let media_changed = old_config.media_kind != new_config.media_kind
        || old_config.media_path != new_config.media_path
        || (new_config.media_kind == MediaKind::Builtin
            && old_config.builtin_theme != new_config.builtin_theme)
        || (new_config.media_kind == MediaKind::Video && old_config.fps != new_config.fps)
        || (new_config.media_kind == MediaKind::Gif && (old_config.fps == 0) != (new_config.fps == 0));

    if media_changed {
        let kind = new_config.media_kind.clone();
        let theme = new_config.builtin_theme.clone();
        let path = new_config.media_path.clone();
        let fps = new_config.fps;

        // Decode off the UI/IPC thread without holding any mutex
        let decoded = tauri::async_runtime::spawn_blocking(move || {
            decode_media_frames(&kind, &theme, path.as_deref(), fps)
        })
        .await
        .map_err(|e| format!("后台解码任务中断: {e}"))??;

        engine.compositor.lock().replace_media(decoded);
    }

    save_persisted_config(&new_config);
    *engine.config.lock() = new_config;
    engine.config_dirty.store(true, Ordering::Relaxed);

    Ok(AppStateSnapshot {
        config: engine.config.lock().clone(),
        telemetry: engine.telemetry.lock().clone(),
        device: engine.device.lock().clone(),
        cached_frames: engine.compositor.lock().frame_count(),
    })
}

#[tauri::command]
fn get_preview_frame(engine: tauri::State<'_, Arc<SharedEngine>>) -> tauri::ipc::Response {
    let bytes = engine.compositor.lock().current_preview_rgba240();
    tauri::ipc::Response::new(bytes)
}

#[tauri::command]
fn get_moontide_preview(engine: tauri::State<'_, Arc<SharedEngine>>) -> tauri::ipc::Response {
 let config = engine.config.lock().clone();
 let telemetry = engine.telemetry.lock().clone();
 let rgba = engine.compositor.lock().moontide_preview(&config, &telemetry);
 tauri::ipc::Response::new(rgba)
}

#[tauri::command]
fn install_pawnio() -> Result<(), String> {
    pawnio::install_embedded_pawnio()
}

#[tauri::command]
fn relaunch_admin(app: AppHandle, engine: tauri::State<'_, Arc<SharedEngine>>) -> Result<(), String> {
    // Release single-instance mutex BEFORE launching elevated process so new instance won't exit immediately
    release_single_instance_mutex();
    if let Err(e) = relaunch_as_admin() {
        // User cancelled UAC: re-acquire mutex and keep current instance running
        let _ = acquire_single_instance_mutex();
        return Err(e);
    }
    engine.force_quit.store(true, Ordering::Relaxed);
    // Explicitly destroy WebView2 window before exiting so no orphaned white window remains
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.destroy();
    }
    std::thread::sleep(Duration::from_millis(260));
    app.exit(0);
    Ok(())
}

async fn admin_startup_state(desired: Option<bool>) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || startup::admin_startup(desired))
        .await
        .map_err(|_| "登录启动操作失败".to_string())?
        .map_err(String::from)
}

#[tauri::command]
async fn get_admin_startup() -> Result<bool, String> {
    admin_startup_state(None).await
}

#[tauri::command]
async fn set_admin_startup(enabled: bool) -> Result<bool, String> {
    admin_startup_state(Some(enabled)).await
}

fn webview_data_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".to_string());
    let sub = if is_elevated() {
        "WebView_Admin"
    } else {
        "WebView_User"
    };
    PathBuf::from(base).join("VK-Cool-Lite").join(sub)
}

fn force_focus_window(win: &tauri::WebviewWindow) {
    let _ = win.unminimize();
    let _ = win.show();
    if let Ok(hwnd) = win.hwnd() {
        bring_hwnd_to_foreground(hwnd.0 as isize);
    }
    let _ = win.set_focus();
}

fn open_or_focus_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        force_focus_window(&win);
        return;
    }

    let mut builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("VK-Cool Lite")
        .data_directory(webview_data_dir())
        .inner_size(960.0, 640.0)
        .min_inner_size(900.0, 600.0)
        .resizable(true)
        .focused(true)
        .visible(true)
        .center();
    if let Ok(win_icon) = tauri::image::Image::from_bytes(include_bytes!("../icons/icon.png")) {
        builder = builder.icon(win_icon).unwrap_or_else(|_| {
            WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        });
    }
    if let Ok(win) = builder.build()
    {
        force_focus_window(&win);
        // Re-assert foreground once WebView2 completes initial paint so it never drops behind other apps
        let app_clone = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(140));
            let app_inner = app_clone.clone();
            let _ = app_clone.run_on_main_thread(move || {
                if let Some(w) = app_inner.get_webview_window("main") {
                    force_focus_window(&w);
                }
            });
        });
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // The elevated helper only changes the scheduled task, never starts the engine.
    if let Some(enabled) = startup::helper_action(std::env::args_os().skip(1)) {
        let _ = startup::run_helper(enabled);
        return;
    }
    let start_silent = startup::start_silent(std::env::args_os().skip(1));
    if !acquire_single_instance_mutex() {
        return;
    }

    let engine = Arc::new(SharedEngine::new());
    spawn_initial_media_restore(Arc::clone(&engine));
    spawn_engine_loop(Arc::clone(&engine));

    let engine_for_run = Arc::clone(&engine);

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(engine)
        .invoke_handler(tauri::generate_handler![
            get_state,
            get_preview_frame,
            get_moontide_preview,
            apply_config,
            relaunch_admin,
            get_admin_startup,
            set_admin_startup,
            install_pawnio
        ])
        .setup(move |app| {
            let show_item = MenuItem::with_id(app, "show", "打开控制台", true, None::<&str>)?;
            let toggle_item = MenuItem::with_id(app, "toggle", "暂停 / 恢复推屏", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "退出 VK-Cool Lite", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_item, &toggle_item, &quit_item])?;

            let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png"))?;
            let _tray = TrayIconBuilder::new()
                .icon(icon)
                .tooltip("VK-Cool Lite · 低功耗推屏引擎运行中")
                .menu(&menu)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => open_or_focus_main_window(app),
                    "toggle" => {
                        let eng = app.state::<Arc<SharedEngine>>();
                        let mut cfg = eng.config.lock();
                        cfg.pushing = !cfg.pushing;
                        save_persisted_config(&cfg);
                        eng.config_dirty.store(true, Ordering::Relaxed);
                    }
                    "quit" => {
                        let eng = app.state::<Arc<SharedEngine>>();
                        eng.force_quit.store(true, Ordering::Relaxed);
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| match event {
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    }
                    | TrayIconEvent::DoubleClick {
                        button: MouseButton::Left,
                        ..
                    } => {
                        open_or_focus_main_window(tray.app_handle());
                    }
                    _ => {}
                })
                .build(app)?;

            let wake_handle = app.handle().clone();
            spawn_wake_event_listener(move || {
                let h = wake_handle.clone();
                let _ = wake_handle.run_on_main_thread(move || {
                    open_or_focus_main_window(&h);
                });
            });


            if !start_silent {
                open_or_focus_main_window(app.handle());
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(move |_app_handle, event| {
            if let RunEvent::ExitRequested { api, .. } = event {
                if !engine_for_run.force_quit.load(Ordering::Relaxed) {
                    api.prevent_exit();
                }
            }
        });
}
