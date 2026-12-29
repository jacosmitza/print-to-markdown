// Author: Jaco Smit & Google Gemini
// Date: 2026-12-25
// Purpose: Level 3 desktop tray application and frameless, always-on-top, movable floating
//          drag-and-drop dock with status messages, PDF password modal, and output folder prompt.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::Duration;

use eframe::egui::{self, Color32, RichText, ViewportCommand};
use notify::{EventKind, RecursiveMode, Watcher};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent};
use zeroize::Zeroizing;

use print_to_markdown::config::{default_logs_dir, default_spool_dir, AppConfig};
use print_to_markdown::convert::{
    convert_file_to_markdown_with_options, ConversionError, ConversionOptions, ConversionStatus,
    SupportedFormat,
};
use print_to_markdown::instance::{
    clear_own_instance_record, instance_lock_path, write_instance_record,
};
use print_to_markdown::logger::{log_event, LogLevel};
use print_to_markdown::security::{sanitise_filename, write_atomic};
use print_to_markdown::watcher::{ensure_spool_layout, quarantine_failed};

use crate::office_detect::detect_source_info;

const MAX_LOG_ITEMS: usize = 30;

enum UiMessage {
    ShowDock,
    OpenOutputFolder,
    OpenLogsFolder,
    ChooseRememberedFolder,
    ToggleWatcher,
    InstallPrinter,
    OpenExtensionClipper,
    OpenExtensionPrinter,
    QuitApp,
    SpoolFileArrived(PathBuf),
    JobFinished(JobResult),
}

struct JobResult {
    file_name: String,
    source_path: PathBuf,
    output_dir: Option<PathBuf>,
    output_path: Option<PathBuf>,
    output_stem: String,
    is_spool: bool,
    outcome: JobOutcome,
}

enum JobOutcome {
    Success {
        pages: usize,
        elapsed_ms: u128,
        scanned_warning: usize,
    },
    PasswordRequired,
    InvalidPassword,
    Error(String),
}

struct PendingPassword {
    source_path: PathBuf,
    output_dir: PathBuf,
    output_stem: String,
    is_spool: bool,
    error_message: Option<String>,
    password_input: Zeroizing<String>,
    show_password: bool,
    focus_requested: bool,
}

struct PendingSavePrompt {
    source_path: PathBuf,
    output_stem: String,
    is_spool: bool,
    suggested_dir: PathBuf,
    reason: String,
    remember_folder: bool,
}

struct StatusEntry {
    is_error: bool,
    text: String,
}

pub fn run_tray_dock() -> Result<(), eframe::Error> {
    let config = AppConfig::load().unwrap_or_default();
    let spool_dir = config
        .spool_dir
        .clone()
        .or_else(|| default_spool_dir().ok())
        .unwrap_or_else(|| PathBuf::from("spool"));
    let fallback_out = config.resolve_output_dir(None).suggested_dir;
    let _ = ensure_spool_layout(&spool_dir, &fallback_out);

    let (tx, rx) = mpsc::channel::<UiMessage>();
    let watcher_active = Arc::new(AtomicBool::new(config.watcher_enabled));
    let shared_ctx: Arc<Mutex<Option<egui::Context>>> = Arc::new(Mutex::new(None));

    let tray_state = build_system_tray(tx.clone(), Arc::clone(&shared_ctx));
    start_spool_watcher_thread(
        spool_dir.clone(),
        tx.clone(),
        Arc::clone(&watcher_active),
        Arc::clone(&shared_ctx),
    );

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Print to Markdown")
        .with_decorations(false)
        .with_always_on_top()
        .with_transparent(false)
        .with_resizable(false)
        .with_visible(false) // Starts sleeping quietly in the notification tray until clicked.
        .with_inner_size([360.0, 290.0]);

    if let Some([x, y]) = config.dock_position {
        viewport = viewport.with_position([x, y]);
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    log_event(
        LogLevel::Info,
        "tray",
        "Started tray dock (sleeping until clicked)",
    );

    eframe::run_native(
        "Print to Markdown",
        options,
        Box::new(move |cc| {
            if let Ok(mut guard) = shared_ctx.lock() {
                *guard = Some(cc.egui_ctx.clone());
            }
            Ok(Box::new(PrintToMdApp {
                config,
                spool_dir,
                tx,
                rx,
                _tray: tray_state,
                watcher_active,
                dock_visible: false,
                busy_count: 0,
                statuses: VecDeque::from([StatusEntry {
                    is_error: false,
                    text: "Ready — drop PDF, Word, Excel, PowerPoint, EML, or images (OCR) here."
                        .to_string(),
                }]),
                pending_passwords: VecDeque::new(),
                pending_saves: VecDeque::new(),
            }))
        }),
    )
}

struct TrayHolder {
    _icon: Option<TrayIcon>,
}

fn build_system_tray(
    tx: Sender<UiMessage>,
    shared_ctx: Arc<Mutex<Option<egui::Context>>>,
) -> TrayHolder {
    let menu = Menu::new();
    let item_open = MenuItem::new("Open Floating Dock", true, None);
    let item_out = MenuItem::new("Open Output Folder", true, None);
    let item_remember = MenuItem::new("Remembered Folder Settings...", true, None);
    let item_watcher = MenuItem::new("Pause / Resume Watcher", true, None);
    let item_install_printer = MenuItem::new("Install Print to MD Printer", true, None);
    let item_logs = MenuItem::new("Open Logs Folder", true, None);
    let item_ext_clipper = MenuItem::new("Level 2: Get Obsidian Clipper (Browser)", true, None);
    let item_ext_printer = MenuItem::new("Level 2: Get Markdown Printer (Browser)", true, None);
    let item_quit = MenuItem::new("Exit", true, None);

    let _ = menu.append(&item_open);
    let _ = menu.append(&item_out);
    let _ = menu.append(&item_remember);
    let _ = menu.append(&item_watcher);
    let _ = menu.append(&item_install_printer);
    let _ = menu.append(&item_logs);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&item_ext_clipper);
    let _ = menu.append(&item_ext_printer);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&item_quit);

    let icon = make_tray_icon();
    let tray_icon = icon.and_then(|ic| {
        TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("Print to Markdown — double-click to open dock")
            .with_icon(ic)
            .build()
            .ok()
    });

    let open_id = item_open.id().clone();
    let out_id = item_out.id().clone();
    let remember_id = item_remember.id().clone();
    let watcher_id = item_watcher.id().clone();
    let install_printer_id = item_install_printer.id().clone();
    let logs_id = item_logs.id().clone();
    let ext_clipper_id = item_ext_clipper.id().clone();
    let ext_printer_id = item_ext_printer.id().clone();
    let quit_id = item_quit.id().clone();

    std::thread::spawn(move || {
        let menu_rx = MenuEvent::receiver();
        let tray_rx = TrayIconEvent::receiver();
        loop {
            if let Ok(event) = menu_rx.try_recv() {
                if event.id == open_id {
                    let _ = tx.send(UiMessage::ShowDock);
                    wake_dock_window(&shared_ctx);
                } else if event.id == out_id {
                    let _ = tx.send(UiMessage::OpenOutputFolder);
                    request_repaint(&shared_ctx);
                } else if event.id == remember_id {
                    let _ = tx.send(UiMessage::ChooseRememberedFolder);
                    request_repaint(&shared_ctx);
                } else if event.id == watcher_id {
                    let _ = tx.send(UiMessage::ToggleWatcher);
                    request_repaint(&shared_ctx);
                } else if event.id == install_printer_id {
                    let _ = tx.send(UiMessage::InstallPrinter);
                    wake_dock_window(&shared_ctx);
                } else if event.id == logs_id {
                    let _ = tx.send(UiMessage::OpenLogsFolder);
                    request_repaint(&shared_ctx);
                } else if event.id == ext_clipper_id {
                    let _ = tx.send(UiMessage::OpenExtensionClipper);
                    request_repaint(&shared_ctx);
                } else if event.id == ext_printer_id {
                    let _ = tx.send(UiMessage::OpenExtensionPrinter);
                    request_repaint(&shared_ctx);
                } else if event.id == quit_id {
                    log_event(LogLevel::Info, "tray", "Exiting via tray menu");
                    if let Some(lock_path) = instance_lock_path() {
                        clear_own_instance_record(&lock_path);
                    }
                    let _ = tx.send(UiMessage::QuitApp);
                    std::process::exit(0);
                }
            }
            if let Ok(TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            }) = tray_rx.try_recv()
            {
                let _ = tx.send(UiMessage::ShowDock);
                wake_dock_window(&shared_ctx);
            }
            std::thread::sleep(Duration::from_millis(60));
        }
    });

    TrayHolder { _icon: tray_icon }
}

fn make_tray_icon() -> Option<Icon> {
    // 32x32 high-contrast slate/teal icon matching assets/icon.svg, displaying ".md".
    const SIZE: usize = 32;
    let mut rgba = vec![0u8; SIZE * SIZE * 4];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let idx = (y * SIZE + x) * 4;
            let border = x < 2 || y < 2 || x >= SIZE - 2 || y >= SIZE - 2;
            let corner = (x < 2 && y < 2)
                || (x >= SIZE - 2 && y < 2)
                || (x < 2 && y >= SIZE - 2)
                || (x >= SIZE - 2 && y >= SIZE - 2);
            let (r, g, b, a) = if corner {
                (0, 0, 0, 0)
            } else if border {
                (30, 41, 59, 255)
            } else {
                (14, 116, 144, 255)
            };
            rgba[idx] = r;
            rgba[idx + 1] = g;
            rgba[idx + 2] = b;
            rgba[idx + 3] = a;
        }
    }

    // Crisp pixel glyphs for ".md" (white #f8fafc) centred vertically inside the 32x32 badge.
    const GLYPHS: [&str; 9] = [
        ".......................##..", // y=11
        ".......................##..", // y=12
        ".......................##..", // y=13
        ".....##..##.##.##...#####..", // y=14
        ".....###.##.###.##.##..##..", // y=15
        ".....##.###.##..##.##..##..", // y=16
        ".....##..##.##..##.##..##..", // y=17
        ".##..##..##.##..##.##..##..", // y=18
        ".##..##..##.##..##..#####..", // y=19
    ];
    let x_offset = 2usize;
    let y_offset = 12usize;
    for (row_i, row) in GLYPHS.iter().enumerate() {
        for (col_i, ch) in row.chars().enumerate() {
            if ch == '#' {
                let x = x_offset + col_i;
                let y = y_offset + row_i;
                if x < SIZE && y < SIZE {
                    let idx = (y * SIZE + x) * 4;
                    rgba[idx] = 248;
                    rgba[idx + 1] = 250;
                    rgba[idx + 2] = 252;
                    rgba[idx + 3] = 255;
                }
            }
        }
    }

    Icon::from_rgba(rgba, SIZE as u32, SIZE as u32).ok()
}

fn request_repaint(shared_ctx: &Arc<Mutex<Option<egui::Context>>>) {
    if let Ok(guard) = shared_ctx.lock() {
        if let Some(ref ctx) = *guard {
            ctx.request_repaint();
        }
    }
}

/// Wakes a hidden/minimised floating dock window on Windows immediately (since winit stops
/// pumping redraws for hidden HWNDs) and triggers an egui repaint.
fn wake_dock_window(shared_ctx: &Arc<Mutex<Option<egui::Context>>>) {
    #[cfg(target_os = "windows")]
    #[allow(unsafe_code)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
        };
        let title: Vec<u16> = "Print to Markdown\0".encode_utf16().collect();
        // SAFETY: title is NUL-terminated UTF-16; returned HWND is checked for null before use.
        unsafe {
            let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
            if !hwnd.is_null() {
                ShowWindow(hwnd, SW_SHOW);
                ShowWindow(hwnd, SW_RESTORE);
                SetForegroundWindow(hwnd);
            }
        }
    }
    request_repaint(shared_ctx);
}

fn start_spool_watcher_thread(
    spool_dir: PathBuf,
    tx: Sender<UiMessage>,
    active: Arc<AtomicBool>,
    shared_ctx: Arc<Mutex<Option<egui::Context>>>,
) {
    std::thread::spawn(move || {
        let failed_dir = spool_dir.join("failed");
        let (fs_tx, fs_rx) = mpsc::channel();
        let Ok(mut watcher) = notify::recommended_watcher(move |res| {
            let _ = fs_tx.send(res);
        }) else {
            log_event(
                LogLevel::Error,
                "tray-watcher",
                "Could not start filesystem watcher",
            );
            return;
        };

        if watcher
            .watch(&spool_dir, RecursiveMode::NonRecursive)
            .is_err()
        {
            log_event(
                LogLevel::Error,
                "tray-watcher",
                "Could not subscribe to spool directory",
            );
            return;
        }

        while let Ok(Ok(event)) = fs_rx.recv() {
            if !active.load(Ordering::Relaxed) {
                continue;
            }
            if !matches!(event.kind, EventKind::Create(_) | EventKind::Modify(_)) {
                continue;
            }
            for path in event.paths {
                if !path.is_file() || path.starts_with(&failed_dir) {
                    continue;
                }
                if SupportedFormat::from_path(&path).is_none() {
                    continue;
                }
                let fname = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                // Ignore already-claimed job files so renaming incoming.pdf does not fire twice.
                if fname.starts_with("print-job-") {
                    continue;
                }
                // Wait briefly for spoolsv.exe to finish flushing bytes to disk before moving.
                let job_path = if fname == "incoming.pdf" {
                    match claim_incoming_spool_job(&path, &spool_dir) {
                        Some(claimed) => claimed,
                        None => continue,
                    }
                } else {
                    path
                };
                let _ = tx.send(UiMessage::SpoolFileArrived(job_path));
                wake_dock_window(&shared_ctx);
            }
        }
    });
}

/// Waits until `incoming.pdf` stops growing and atomically renames it to a unique
/// `print-job-<unix_ms>.pdf` so consecutive prints never overwrite each other.
fn claim_incoming_spool_job(incoming: &Path, spool_dir: &Path) -> Option<PathBuf> {
    let mut prev_len: Option<u64> = None;
    for _ in 0..20 {
        let len = std::fs::metadata(incoming).ok()?.len();
        if len > 0 && prev_len == Some(len) {
            break;
        }
        prev_len = Some(len);
        std::thread::sleep(Duration::from_millis(150));
    }
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let dest = spool_dir.join(format!("print-job-{ts}.pdf"));
    if std::fs::rename(incoming, &dest).is_ok() {
        Some(dest)
    } else {
        None
    }
}

struct PrintToMdApp {
    config: AppConfig,
    spool_dir: PathBuf,
    tx: Sender<UiMessage>,
    rx: Receiver<UiMessage>,
    _tray: TrayHolder,
    watcher_active: Arc<AtomicBool>,
    dock_visible: bool,
    busy_count: usize,
    statuses: VecDeque<StatusEntry>,
    pending_passwords: VecDeque<PendingPassword>,
    pending_saves: VecDeque<PendingSavePrompt>,
}

impl PrintToMdApp {
    fn push_status(&mut self, is_error: bool, text: String) {
        self.statuses.push_front(StatusEntry { is_error, text });
        while self.statuses.len() > MAX_LOG_ITEMS {
            self.statuses.pop_back();
        }
    }

    fn set_dock_visible(&mut self, ctx: &egui::Context, visible: bool) {
        self.dock_visible = visible;
        if visible {
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        } else {
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
    }

    fn queue_save_prompt(&mut self, ctx: &egui::Context, source_path: PathBuf, is_spool: bool) {
        let detected = detect_source_info(Some(&source_path), Some(&self.spool_dir));
        let resolution = self.config.resolve_output_dir(detected.folder.as_deref());
        let output_stem = detected.original_stem.unwrap_or_else(|| {
            source_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("document")
                .to_string()
        });
        self.pending_saves.push_back(PendingSavePrompt {
            source_path,
            output_stem,
            is_spool,
            suggested_dir: resolution.suggested_dir,
            reason: resolution.reason,
            remember_folder: self.config.prefer_remembered_folder,
        });
        self.set_dock_visible(ctx, true);
    }

    fn spawn_conversion(
        &mut self,
        source_path: PathBuf,
        output_dir: PathBuf,
        output_stem: String,
        is_spool: bool,
        pdf_password: Option<Zeroizing<String>>,
    ) {
        self.busy_count += 1;
        if let Some(lock_path) = instance_lock_path() {
            write_instance_record(&lock_path, true);
        }
        let file_name = source_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("document")
            .to_string();
        self.push_status(false, format!("Converting {output_stem}..."));

        let include_front_matter = self.config.include_front_matter;
        let spool_dir = self.spool_dir.clone();
        let tx = self.tx.clone();

        std::thread::spawn(move || {
            let options = ConversionOptions {
                include_front_matter,
                strip_headers_footers: true,
                pdf_password,
            };

            let result = match convert_file_to_markdown_with_options(&source_path, &options) {
                Ok(converted) => {
                    let safe_stem = sanitise_filename(&output_stem);
                    let out_path = output_dir.join(format!("{safe_stem}.md"));
                    match write_atomic(&out_path, converted.markdown.as_bytes()) {
                        Ok(()) => {
                            if is_spool {
                                let _ = std::fs::remove_file(&source_path);
                            }
                            let scanned_warning = match converted.status {
                                ConversionStatus::ScannedWarning(n) => n,
                                ConversionStatus::Ok => 0,
                            };
                            log_event(
                                LogLevel::Info,
                                "convert",
                                &format!(
                                    "Converted {} -> {} (pages={}, elapsed={}ms)",
                                    file_name,
                                    out_path.display(),
                                    converted.pages,
                                    converted.elapsed_ms
                                ),
                            );
                            JobResult {
                                file_name: format!("{safe_stem}.md"),
                                source_path,
                                output_dir: Some(output_dir),
                                output_path: Some(out_path),
                                output_stem,
                                is_spool,
                                outcome: JobOutcome::Success {
                                    pages: converted.pages,
                                    elapsed_ms: converted.elapsed_ms,
                                    scanned_warning,
                                },
                            }
                        }
                        Err(err) => {
                            log_event(
                                LogLevel::Error,
                                "convert",
                                &format!("Write failed for {file_name}: {err}"),
                            );
                            JobResult {
                                file_name,
                                source_path,
                                output_dir: None,
                                output_path: None,
                                output_stem,
                                is_spool,
                                outcome: JobOutcome::Error(err.to_string()),
                            }
                        }
                    }
                }
                Err(ConversionError::PasswordRequired) => JobResult {
                    file_name,
                    source_path,
                    output_dir: Some(output_dir),
                    output_path: None,
                    output_stem,
                    is_spool,
                    outcome: JobOutcome::PasswordRequired,
                },
                Err(ConversionError::InvalidPassword) => JobResult {
                    file_name,
                    source_path,
                    output_dir: Some(output_dir),
                    output_path: None,
                    output_stem,
                    is_spool,
                    outcome: JobOutcome::InvalidPassword,
                },
                Err(err) => {
                    let msg = err.to_string();
                    if is_spool {
                        let _ = quarantine_failed(&source_path, &spool_dir.join("failed"));
                    }
                    log_event(
                        LogLevel::Error,
                        "convert",
                        &format!("Conversion failed for {file_name}: {msg}"),
                    );
                    JobResult {
                        file_name,
                        source_path,
                        output_dir: None,
                        output_path: None,
                        output_stem,
                        is_spool,
                        outcome: JobOutcome::Error(msg),
                    }
                }
            };

            let _ = tx.send(UiMessage::JobFinished(result));
        });
    }

    fn process_messages(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                UiMessage::ShowDock => self.set_dock_visible(ctx, true),
                UiMessage::OpenOutputFolder => {
                    let dir = self.config.resolve_output_dir(None).suggested_dir;
                    open_folder_in_explorer(&dir);
                }
                UiMessage::OpenLogsFolder => {
                    if let Ok(dir) = default_logs_dir() {
                        open_folder_in_explorer(&dir);
                    }
                }
                UiMessage::ChooseRememberedFolder => {
                    if let Some(folder) = rfd::FileDialog::new()
                        .set_title("Choose default remembered output folder")
                        .pick_folder()
                    {
                        self.config.remembered_output_dir = Some(folder.clone());
                        self.config.prefer_remembered_folder = true;
                        let _ = self.config.save();
                        self.push_status(
                            false,
                            format!("Remembered output folder: {}", folder.display()),
                        );
                    }
                }
                UiMessage::ToggleWatcher => {
                    let next = !self.watcher_active.load(Ordering::Relaxed);
                    self.watcher_active.store(next, Ordering::Relaxed);
                    self.config.watcher_enabled = next;
                    let _ = self.config.save();
                    let state = if next { "active" } else { "paused" };
                    self.push_status(false, format!("Spool watcher is now {state}."));
                }
                UiMessage::InstallPrinter => {
                    self.set_dock_visible(ctx, true);
                    match launch_install_printer_script() {
                        Ok(script_path) => {
                            log_event(
                                LogLevel::Info,
                                "tray",
                                &format!(
                                    "Launched elevated printer setup: {}",
                                    script_path.display()
                                ),
                            );
                            self.push_status(
                                false,
                                format!("Launched elevated printer installer ({}). Approve the UAC prompt to finish.", script_path.display()),
                            );
                        }
                        Err(err) => {
                            log_event(LogLevel::Error, "tray", &err);
                            self.push_status(true, err);
                        }
                    }
                }
                UiMessage::OpenExtensionClipper => {
                    open_url_in_browser("https://github.com/obsidianmd/obsidian-clipper");
                    self.push_status(
                        false,
                        "Opened obsidian-clipper page in default browser.".to_string(),
                    );
                }
                UiMessage::OpenExtensionPrinter => {
                    open_url_in_browser("https://github.com/levz0r/markdown-printer");
                    self.push_status(
                        false,
                        "Opened markdown-printer page in default browser.".to_string(),
                    );
                }
                UiMessage::QuitApp => {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                UiMessage::SpoolFileArrived(path) => {
                    self.push_status(
                        false,
                        format!(
                            "Print job arrived: {}",
                            path.file_name().and_then(|n| n.to_str()).unwrap_or("job")
                        ),
                    );
                    self.queue_save_prompt(ctx, path, true);
                }
                UiMessage::JobFinished(res) => {
                    self.busy_count = self.busy_count.saturating_sub(1);
                    if self.busy_count == 0 {
                        if let Some(lock_path) = instance_lock_path() {
                            write_instance_record(&lock_path, false);
                        }
                    }
                    match res.outcome {
                        JobOutcome::Success {
                            pages,
                            elapsed_ms,
                            scanned_warning,
                        } => {
                            let dest = res
                                .output_path
                                .as_ref()
                                .map(|p| p.display().to_string())
                                .unwrap_or_default();
                            let warn = if scanned_warning > 0 {
                                format!(" ({scanned_warning} scanned/image-only page(s))")
                            } else {
                                String::new()
                            };
                            self.push_status(
                                false,
                                format!(
                                    "Saved {} ({pages} page(s), {elapsed_ms} ms){warn} -> {dest}",
                                    res.file_name
                                ),
                            );
                        }
                        JobOutcome::PasswordRequired => {
                            let out_dir = res.output_dir.unwrap_or_else(|| {
                                self.config.resolve_output_dir(None).suggested_dir
                            });
                            self.pending_passwords.push_back(PendingPassword {
                                source_path: res.source_path,
                                output_dir: out_dir,
                                output_stem: res.output_stem,
                                is_spool: res.is_spool,
                                error_message: None,
                                password_input: Zeroizing::new(String::new()),
                                show_password: false,
                                focus_requested: false,
                            });
                            self.set_dock_visible(ctx, true);
                        }
                        JobOutcome::InvalidPassword => {
                            let out_dir = res.output_dir.unwrap_or_else(|| {
                                self.config.resolve_output_dir(None).suggested_dir
                            });
                            self.pending_passwords.push_front(PendingPassword {
                                source_path: res.source_path,
                                output_dir: out_dir,
                                output_stem: res.output_stem,
                                is_spool: res.is_spool,
                                error_message: Some(
                                    "Incorrect password. Please try again.".to_string(),
                                ),
                                password_input: Zeroizing::new(String::new()),
                                show_password: false,
                                focus_requested: false,
                            });
                            self.set_dock_visible(ctx, true);
                        }
                        JobOutcome::Error(err) => {
                            self.push_status(true, format!("Error ({}): {err}", res.file_name));
                        }
                    }
                }
            }
        }
    }
}

impl Drop for PrintToMdApp {
    fn drop(&mut self) {
        if let Some(lock_path) = instance_lock_path() {
            clear_own_instance_record(&lock_path);
        }
    }
}

impl eframe::App for PrintToMdApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.process_messages(ctx);

        // Keep background tray/watcher events responsive without burning CPU.
        ctx.request_repaint_after(Duration::from_millis(120));

        // Capture dropped files anywhere over the floating dock.
        let dropped_paths: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());

        for path in dropped_paths {
            if SupportedFormat::from_path(&path).is_none() {
                self.push_status(
                    true,
                    format!(
                        "Unsupported file: {} (use .pdf, .docx, .xlsx, .pptx, .eml, or images)",
                        path.file_name().and_then(|n| n.to_str()).unwrap_or("file")
                    ),
                );
                continue;
            }
            self.queue_save_prompt(ctx, path, false);
        }

        // Save Folder Prompt modal (Level 1 + Level 3 with queue support, editable filename, and "Remember custom folder").
        let mut save_action: Option<(PathBuf, PathBuf, String, bool, bool)> = None;
        let mut cancel_save = false;
        let save_queue_len = self.pending_saves.len();
        if let Some(prompt) = self.pending_saves.front_mut() {
            let save_title = if save_queue_len > 1 {
                format!("Choose Output Folder (1 of {save_queue_len})")
            } else {
                "Choose Output Folder".to_string()
            };
            egui::Window::new(save_title)
                .id(egui::Id::new("choose_output_folder_modal"))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("File name:");
                        ui.add(
                            egui::TextEdit::singleline(&mut prompt.output_stem)
                                .desired_width(180.0),
                        );
                        ui.label(".md");
                    });
                    ui.label(format!("Suggested ({})", prompt.reason));
                    ui.horizontal(|ui| {
                        ui.monospace(prompt.suggested_dir.display().to_string());
                        if ui.button("Browse...").clicked() {
                            if let Some(chosen) = rfd::FileDialog::new()
                                .set_directory(&prompt.suggested_dir)
                                .pick_folder()
                            {
                                prompt.suggested_dir = chosen;
                                prompt.reason = "Custom folder".to_string();
                            }
                        }
                    });
                    ui.checkbox(&mut prompt.remember_folder, "Remember this custom folder");
                    ui.horizontal(|ui| {
                        if ui.button("Convert & Save").clicked() {
                            save_action = Some((
                                prompt.source_path.clone(),
                                prompt.suggested_dir.clone(),
                                prompt.output_stem.clone(),
                                prompt.is_spool,
                                prompt.remember_folder,
                            ));
                        }
                        if ui.button("Cancel").clicked() {
                            cancel_save = true;
                        }
                    });
                });
        }

        if let Some((src, out_dir, out_stem, is_spool, remember)) = save_action {
            let _ = self.pending_saves.pop_front();
            if remember {
                self.config.remembered_output_dir = Some(out_dir.clone());
                self.config.prefer_remembered_folder = true;
                let _ = self.config.save();
            }
            self.spawn_conversion(src, out_dir, out_stem, is_spool, None);
        } else if cancel_save {
            if let Some(cancelled) = self.pending_saves.pop_front() {
                if cancelled.is_spool {
                    let _ =
                        quarantine_failed(&cancelled.source_path, &self.spool_dir.join("failed"));
                }
                self.push_status(false, "Conversion cancelled by user.".to_string());
            }
        }

        // Encrypted PDF Password Prompt modal (queued so multiple password PDFs all prompt sequentially).
        let mut pw_submit: Option<(PathBuf, PathBuf, String, bool, Zeroizing<String>)> = None;
        let mut pw_cancel = false;
        let pw_queue_len = self.pending_passwords.len();
        if let Some(pw) = self.pending_passwords.front_mut() {
            let pw_title = if pw_queue_len > 1 {
                format!("Password-Protected PDF (1 of {pw_queue_len})")
            } else {
                "Password-Protected PDF".to_string()
            };
            egui::Window::new(pw_title)
                .id(egui::Id::new("pdf_password_modal"))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(format!("Enter password for '{}':", pw.output_stem));
                    if let Some(ref err) = pw.error_message {
                        ui.colored_label(Color32::from_rgb(220, 68, 55), err);
                    }
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut *pw.password_input)
                            .password(!pw.show_password)
                            .hint_text("Enter password...")
                            .desired_width(260.0),
                    );
                    if !pw.focus_requested {
                        resp.request_focus();
                        pw.focus_requested = true;
                    }
                    ui.checkbox(&mut pw.show_password, "Show password");
                    let enter = resp.lost_focus()
                        && ui.input(|i| i.key_pressed(egui::Key::Enter))
                        && !pw.password_input.is_empty();
                    ui.horizontal(|ui| {
                        if ui.button("Unlock & Convert").clicked() || enter {
                            pw_submit = Some((
                                pw.source_path.clone(),
                                pw.output_dir.clone(),
                                pw.output_stem.clone(),
                                pw.is_spool,
                                Zeroizing::new(pw.password_input.as_str().to_string()),
                            ));
                        }
                        if ui.button("Cancel").clicked() {
                            pw_cancel = true;
                        }
                    });
                });
        }

        if let Some((src, out_dir, out_stem, is_spool, password)) = pw_submit {
            let _ = self.pending_passwords.pop_front();
            self.spawn_conversion(src, out_dir, out_stem, is_spool, Some(password));
        } else if pw_cancel {
            if let Some(cancelled) = self.pending_passwords.pop_front() {
                if cancelled.is_spool {
                    let _ =
                        quarantine_failed(&cancelled.source_path, &self.spool_dir.join("failed"));
                }
                self.push_status(false, "Password prompt cancelled.".to_string());
            }
        }

        // Main frameless floating dock UI.
        egui::CentralPanel::default().show(ctx, |ui| {
            let drag_rect = ui.allocate_space(egui::vec2(ui.available_width(), 28.0)).1;
            let drag_resp = ui.interact(drag_rect, ui.id().with("dock_drag"), egui::Sense::drag());
            if drag_resp.dragged() {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }

            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(drag_rect), |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Print to Markdown").strong());
                    let watcher_badge = if self.watcher_active.load(Ordering::Relaxed) {
                        "● Watcher"
                    } else {
                        "○ Paused"
                    };
                    ui.label(RichText::new(watcher_badge).small());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Exit").clicked() {
                            log_event(LogLevel::Info, "dock", "Exiting via dock Exit button");
                            if let Some(lock_path) = instance_lock_path() {
                                clear_own_instance_record(&lock_path);
                            }
                            std::process::exit(0);
                        }
                        if ui.small_button("Hide").clicked() {
                            self.set_dock_visible(ctx, false);
                        }
                    });
                });
            });

            ui.separator();

            // Drag-and-drop target zone.
            let drop_color = if hovering {
                Color32::from_rgb(14, 116, 144)
            } else {
                Color32::from_rgb(51, 65, 85)
            };
            let drop_frame = egui::Frame::default()
                .stroke(egui::Stroke::new(1.5_f32, drop_color))
                .corner_radius(8.0)
                .inner_margin(egui::Margin::same(14));
            drop_frame.show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    let headline = if self.busy_count > 0 {
                        format!("Processing {} file(s)...", self.busy_count)
                    } else if hovering {
                        "Release to convert to Markdown".to_string()
                    } else {
                        "Drop Word, Excel, PowerPoint, EML, PDF, or images (OCR)".to_string()
                    };
                    ui.label(RichText::new(headline).strong());
                    if ui.button("Browse files...").clicked() {
                        if let Some(files) = rfd::FileDialog::new()
                            .add_filter(
                                "Supported Documents & Images",
                                &[
                                    "pdf", "docx", "xlsx", "xlsm", "pptx", "eml", "png", "jpg",
                                    "jpeg", "bmp", "tif", "tiff", "webp", "gif",
                                ],
                            )
                            .pick_files()
                        {
                            for f in files {
                                self.queue_save_prompt(ctx, f, false);
                            }
                        }
                    }
                });
            });

            ui.add_space(6.0);
            ui.label(RichText::new("Status & Errors").small().strong());
            egui::ScrollArea::vertical()
                .max_height(105.0)
                .show(ui, |ui| {
                    for entry in &self.statuses {
                        let color = if entry.is_error {
                            Color32::from_rgb(220, 68, 55)
                        } else {
                            Color32::from_rgb(148, 163, 184)
                        };
                        ui.colored_label(color, &entry.text);
                    }
                });

            ui.separator();
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(
                        "Local-only processing · No telemetry · Assisted with Google Gemini",
                    )
                    .size(10.0),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.hyperlink_to(
                        RichText::new("Donate").size(10.0),
                        "https://ko-fi.com/mrdiealotza",
                    );
                });
            });
        });
    }
}

fn open_folder_in_explorer(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = dir;
    }
}

fn open_url_in_browser(url: &str) {
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer.exe").arg(url).spawn();
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = url;
    }
}

fn find_install_printer_script() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let beside = dir.join("scripts").join("Install-PrintToMarkdown.ps1");
            if beside.is_file() {
                return Some(beside);
            }
            if let Some(parent) = dir.parent() {
                if let Some(grandparent) = parent.parent() {
                    let dev = grandparent
                        .join("scripts")
                        .join("Install-PrintToMarkdown.ps1");
                    if dev.is_file() {
                        return Some(dev);
                    }
                }
            }
        }
    }
    let cwd = PathBuf::from("scripts").join("Install-PrintToMarkdown.ps1");
    if cwd.is_file() {
        return Some(cwd);
    }
    None
}

fn launch_install_printer_script() -> Result<PathBuf, String> {
    let script = find_install_printer_script().ok_or_else(|| {
        "Could not locate scripts\\Install-PrintToMarkdown.ps1 beside the executable.".to_string()
    })?;
    #[cfg(target_os = "windows")]
    {
        let escaped = script.display().to_string().replace('\'', "''");
        let cmd = format!(
            "Start-Process -FilePath 'powershell.exe' -Verb RunAs -ArgumentList '-NoProfile','-ExecutionPolicy','Bypass','-File','{escaped}'"
        );
        std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &cmd])
            .spawn()
            .map_err(|err| format!("Failed to start elevated printer installer: {err}"))?;
        Ok(script)
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err(format!(
            "Printer installation is supported on Windows only ({}).",
            script.display()
        ))
    }
}
