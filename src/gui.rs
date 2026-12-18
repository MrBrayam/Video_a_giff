use crate::converter::{
    ConversionOptions, ConversionResult, LoopMode, ProgressUpdate, QualityPreset, VideoInfo,
    convert_video_to_gif, default_output_path, format_bytes, format_duration,
    parse_time_to_seconds, probe_video,
};
use anyhow::{Result, anyhow};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke, Vec2};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;

const ACCENT: Color32 = Color32::from_rgb(20, 184, 166);
const CARD_BG: Color32 = Color32::from_rgb(28, 31, 38);
const CARD_BORDER: Color32 = Color32::from_rgb(48, 54, 66);
const MUTED: Color32 = Color32::from_rgb(154, 163, 178);
const SUCCESS: Color32 = Color32::from_rgb(52, 211, 153);
const DANGER: Color32 = Color32::from_rgb(248, 113, 113);

enum WorkerMessage {
    Progress(ProgressUpdate),
    Done(Result<ConversionResult>),
}

enum ProbeMessage {
    Loaded(PathBuf, Result<VideoInfo>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum WidthPreset {
    Original,
    Fixed(u32),
    Custom,
}

enum AppStatus {
    Idle,
    Running {
        message: String,
        progress: Option<f32>,
    },
    Success(ConversionResult),
    Error(String),
}

pub struct VideoAGifApp {
    input_path: String,
    output_path: String,
    output_customized: bool,

    fps: u32,
    width_preset: WidthPreset,
    custom_width: u32,
    quality: QualityPreset,
    start_text: String,
    duration_text: String,
    speed: f32,
    loop_infinite: bool,

    video_info: Option<VideoInfo>,
    probing: bool,
    probe_rx: Option<Receiver<ProbeMessage>>,

    status: AppStatus,
    worker_rx: Option<Receiver<WorkerMessage>>,
    cancel_flag: Option<Arc<AtomicBool>>,
}

impl VideoAGifApp {
    pub fn new(initial_input: Option<PathBuf>) -> Self {
        let mut app = Self {
            input_path: String::new(),
            output_path: String::new(),
            output_customized: false,
            fps: 15,
            width_preset: WidthPreset::Fixed(480),
            custom_width: 640,
            quality: QualityPreset::Media,
            start_text: String::new(),
            duration_text: String::new(),
            speed: 1.0,
            loop_infinite: true,
            video_info: None,
            probing: false,
            probe_rx: None,
            status: AppStatus::Idle,
            worker_rx: None,
            cancel_flag: None,
        };

        if let Some(path) = initial_input {
            app.set_input_path(path, None);
        }

        app
    }

    fn is_running(&self) -> bool {
        matches!(self.status, AppStatus::Running { .. })
    }

    fn selected_width(&self) -> Option<u32> {
        match self.width_preset {
            WidthPreset::Original => None,
            WidthPreset::Fixed(w) => Some(w),
            WidthPreset::Custom => Some(self.custom_width.max(32)),
        }
    }

    fn set_input_path(&mut self, path: PathBuf, ctx: Option<&egui::Context>) {
        self.input_path = path.display().to_string();
        if !self.output_customized || self.output_path.trim().is_empty() {
            self.output_path = default_output_path(&path).display().to_string();
            self.output_customized = false;
        }
        self.video_info = None;
        self.probing = true;

        let (tx, rx) = mpsc::channel();
        self.probe_rx = Some(rx);
        let ctx_clone = ctx.cloned();

        thread::spawn(move || {
            let res = probe_video(&path);
            let _ = tx.send(ProbeMessage::Loaded(path, res));
            if let Some(c) = ctx_clone {
                c.request_repaint();
            }
        });
    }

    fn start_conversion(&mut self, ctx: &egui::Context) {
        let input = PathBuf::from(self.input_path.trim());
        if self.input_path.trim().is_empty() || !input.exists() {
            self.status = AppStatus::Error(
                "Selecciona un archivo de video válido antes de convertir.".to_string(),
            );
            return;
        }

        let output = if self.output_path.trim().is_empty() {
            let auto = default_output_path(&input);
            self.output_path = auto.display().to_string();
            auto
        } else {
            PathBuf::from(self.output_path.trim())
        };

        let start_seconds = if self.start_text.trim().is_empty() {
            None
        } else {
            match parse_time_to_seconds(&self.start_text) {
                Ok(v) => Some(v),
                Err(e) => {
                    self.status = AppStatus::Error(format!("Tiempo de inicio inválido: {e}"));
                    return;
                }
            }
        };

        let duration_seconds = if self.duration_text.trim().is_empty() {
            None
        } else {
            match parse_time_to_seconds(&self.duration_text) {
                Ok(v) if v > 0.0 => Some(v),
                Ok(_) => {
                    self.status =
                        AppStatus::Error("La duración debe ser mayor que 0.".to_string());
                    return;
                }
                Err(e) => {
                    self.status = AppStatus::Error(format!("Duración inválida: {e}"));
                    return;
                }
            }
        };

        let opts = ConversionOptions {
            input,
            output,
            fps: self.fps,
            width: self.selected_width(),
            start_seconds,
            duration_seconds,
            speed: self.speed,
            quality: self.quality,
            loop_mode: if self.loop_infinite {
                LoopMode::Infinito
            } else {
                LoopMode::UnaVez
            },
            overwrite: true,
        };

        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = Arc::clone(&cancel);
        let (tx, rx) = mpsc::channel();
        let ctx_clone = ctx.clone();

        self.cancel_flag = Some(cancel);
        self.worker_rx = Some(rx);
        self.status = AppStatus::Running {
            message: "Preparando conversión...".to_string(),
            progress: None,
        };

        thread::spawn(move || {
            let tx_prog = tx.clone();
            let ctx_prog = ctx_clone.clone();
            let result = convert_video_to_gif(&opts, cancel_worker, move |update| {
                let _ = tx_prog.send(WorkerMessage::Progress(update));
                ctx_prog.request_repaint();
            });
            let _ = tx.send(WorkerMessage::Done(result));
            ctx_clone.request_repaint();
        });
    }

    fn poll_background_tasks(&mut self) {
        if let Some(rx) = &self.probe_rx
            && let Ok(ProbeMessage::Loaded(path, res)) = rx.try_recv()
        {
            self.probing = false;
            self.probe_rx = None;
            if PathBuf::from(self.input_path.trim()) == path {
                self.video_info = res.ok();
            }
        }

        let mut finished = false;
        if let Some(rx) = &self.worker_rx {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    WorkerMessage::Progress(ProgressUpdate::DownloadingFfmpeg {
                        downloaded_bytes,
                        total_bytes,
                    }) => {
                        let (progress, detail) = if total_bytes > 0 {
                            let ratio = (downloaded_bytes as f32 / total_bytes as f32).clamp(0.0, 1.0);
                            (
                                Some(ratio),
                                format!(
                                    "Descargando FFmpeg (primera vez): {} / {}",
                                    format_bytes(downloaded_bytes),
                                    format_bytes(total_bytes)
                                ),
                            )
                        } else {
                            (
                                None,
                                "Conectando para descargar FFmpeg (primera vez)...".to_string(),
                            )
                        };
                        self.status = AppStatus::Running {
                            message: detail,
                            progress,
                        };
                    }
                    WorkerMessage::Progress(ProgressUpdate::UnpackingFfmpeg) => {
                        self.status = AppStatus::Running {
                            message: "Descomprimiendo FFmpeg...".to_string(),
                            progress: None,
                        };
                    }
                    WorkerMessage::Progress(ProgressUpdate::Probing) => {
                        self.status = AppStatus::Running {
                            message: "Analizando video y generando paleta de colores...".to_string(),
                            progress: Some(0.05),
                        };
                    }
                    WorkerMessage::Progress(ProgressUpdate::Converting {
                        progress,
                        frame,
                        current_time,
                        speed,
                    }) => {
                        let pct = progress.map(|p| format!("{:.0}% · ", p * 100.0)).unwrap_or_default();
                        self.status = AppStatus::Running {
                            message: format!(
                                "Convirtiendo... {pct}Frame {frame} · {current_time} ({speed:.1}x)"
                            ),
                            progress,
                        };
                    }
                    WorkerMessage::Done(Ok(res)) => {
                        self.status = AppStatus::Success(res);
                        finished = true;
                    }
                    WorkerMessage::Done(Err(err)) => {
                        self.status = AppStatus::Error(err.to_string());
                        finished = true;
                    }
                }
            }
        }

        if finished {
            self.worker_rx = None;
            self.cancel_flag = None;
        }
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        if self.is_running() {
            return;
        }
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if let Some(first) = dropped.into_iter().next() {
            self.set_input_path(first, Some(ctx));
        }
    }
}

impl eframe::App for VideoAGifApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_background_tasks();
        self.handle_dropped_files(&ctx);

        let hovering_file = !self.is_running() && ctx.input(|i| !i.raw.hovered_files.is_empty());

        egui::CentralPanel::default()
            .frame(
                egui::Frame::central_panel(ui.style())
                    .fill(Color32::from_rgb(18, 20, 25))
                    .inner_margin(Margin::same(20)),
            )
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    // Encabezado
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Video a GIF")
                                .size(24.0)
                                .strong()
                                .color(Color32::WHITE),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                RichText::new("Sin audio · Paleta optimizada")
                                    .size(12.0)
                                    .color(MUTED),
                            );
                        });
                    });
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("Arrastra un video a esta ventana o selecciónalo para convertirlo a GIF.")
                            .size(13.0)
                            .color(MUTED),
                    );

                    ui.add_space(14.0);

                    // Tarjeta de archivos
                    card_frame().show(ui, |ui| {
                        ui.label(RichText::new("Archivos").strong().size(14.0).color(Color32::WHITE));
                        ui.add_space(8.0);

                        let disabled = self.is_running();

                        ui.label(RichText::new("Video de entrada").size(12.0).color(MUTED));
                        ui.horizontal(|ui| {
                            let resp = ui.add_enabled(
                                !disabled,
                                egui::TextEdit::singleline(&mut self.input_path)
                                    .hint_text("Selecciona o arrastra un video (MP4, MOV, MKV, WebM, AVI)...")
                                    .desired_width(ui.available_width() - 120.0),
                            );
                            if resp.lost_focus() && !self.input_path.trim().is_empty() {
                                let p = PathBuf::from(self.input_path.trim());
                                if p.exists() {
                                    self.set_input_path(p, Some(&ctx));
                                }
                            }
                            if ui
                                .add_enabled(
                                    !disabled,
                                    egui::Button::new("Elegir video...").min_size(Vec2::new(112.0, 26.0)),
                                )
                                .clicked()
                                && let Some(path) = rfd::FileDialog::new()
                                    .set_title("Seleccionar video")
                                    .add_filter(
                                        "Videos",
                                        &["mp4", "mov", "mkv", "webm", "avi", "wmv", "flv", "m4v", "gif"],
                                    )
                                    .pick_file()
                            {
                                self.set_input_path(path, Some(&ctx));
                            }
                        });

                        // Metadatos del video
                        if self.probing {
                            ui.add_space(4.0);
                            ui.label(RichText::new("Leyendo metadatos del video...").size(12.0).color(MUTED));
                        } else if let Some(info) = &self.video_info {
                            ui.add_space(6.0);
                            let mut parts: Vec<String> = Vec::new();
                            if let (Some(w), Some(h)) = (info.width, info.height) {
                                parts.push(format!("{w}×{h}"));
                            }
                            if let Some(d) = info.duration_secs {
                                parts.push(format!("Duración: {}", format_duration(d)));
                            }
                            if let Some(fps) = info.fps {
                                parts.push(format!("{fps:.1} FPS"));
                            }
                            if info.file_size_bytes > 0 {
                                parts.push(format_bytes(info.file_size_bytes));
                            }
                            if !parts.is_empty() {
                                ui.label(
                                    RichText::new(parts.join("  ·  "))
                                        .size(12.0)
                                        .color(ACCENT),
                                );
                            }
                        }

                        ui.add_space(10.0);
                        ui.label(RichText::new("Archivo GIF de salida").size(12.0).color(MUTED));
                        ui.horizontal(|ui| {
                            let resp = ui.add_enabled(
                                !disabled,
                                egui::TextEdit::singleline(&mut self.output_path)
                                    .hint_text("Se generará automáticamente junto al video")
                                    .desired_width(ui.available_width() - 120.0),
                            );
                            if resp.changed() {
                                self.output_customized = true;
                            }
                            if ui
                                .add_enabled(
                                    !disabled,
                                    egui::Button::new("Guardar como...").min_size(Vec2::new(112.0, 26.0)),
                                )
                                .clicked()
                            {
                                let mut dialog = rfd::FileDialog::new()
                                    .set_title("Guardar GIF como")
                                    .add_filter("Imagen GIF", &["gif"]);
                                if !self.output_path.trim().is_empty() {
                                    let out = PathBuf::from(self.output_path.trim());
                                    if let Some(name) = out.file_name().and_then(|n| n.to_str()) {
                                        dialog = dialog.set_file_name(name);
                                    }
                                    if let Some(dir) = out.parent()
                                        && dir.exists()
                                    {
                                        dialog = dialog.set_directory(dir);
                                    }
                                }
                                if let Some(path) = dialog.save_file() {
                                    self.output_path = path.display().to_string();
                                    self.output_customized = true;
                                }
                            }
                        });
                    });

                    ui.add_space(12.0);

                    // Tarjeta de ajustes
                    card_frame().show(ui, |ui| {
                        ui.label(RichText::new("Ajustes del GIF").strong().size(14.0).color(Color32::WHITE));
                        ui.add_space(10.0);

                        let disabled = self.is_running();

                        ui.add_enabled_ui(!disabled, |ui| {
                            // FPS
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Cuadros por segundo (FPS):").size(13.0));
                                ui.add(egui::Slider::new(&mut self.fps, 5..=30).suffix(" fps"));
                                for preset in [10, 15, 24] {
                                    if ui.selectable_label(self.fps == preset, format!("{preset}")).clicked() {
                                        self.fps = preset;
                                    }
                                }
                            });

                            ui.add_space(8.0);

                            // Ancho
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("Ancho:").size(13.0));
                                if ui.selectable_label(self.width_preset == WidthPreset::Original, "Original").clicked() {
                                    self.width_preset = WidthPreset::Original;
                                }
                                for w in [320, 480, 640, 800, 1080] {
                                    if ui
                                        .selectable_label(self.width_preset == WidthPreset::Fixed(w), format!("{w}px"))
                                        .clicked()
                                    {
                                        self.width_preset = WidthPreset::Fixed(w);
                                    }
                                }
                                if ui.selectable_label(self.width_preset == WidthPreset::Custom, "Otro").clicked() {
                                    self.width_preset = WidthPreset::Custom;
                                }
                                if self.width_preset == WidthPreset::Custom {
                                    ui.add(
                                        egui::DragValue::new(&mut self.custom_width)
                                            .range(64..=3840)
                                            .suffix(" px"),
                                    );
                                }
                            });

                            ui.add_space(8.0);

                            // Calidad
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("Calidad:").size(13.0));
                                for preset in QualityPreset::ALL {
                                    if ui.selectable_label(self.quality == preset, preset.label()).clicked() {
                                        self.quality = preset;
                                    }
                                }
                            });

                            ui.add_space(10.0);
                            ui.separator();
                            ui.add_space(8.0);

                            // Recorte y velocidad
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Inicio:").size(13.0));
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.start_text)
                                        .hint_text("00:00 (opcional)")
                                        .desired_width(115.0),
                                );
                                ui.add_space(12.0);
                                ui.label(RichText::new("Duración:").size(13.0));
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.duration_text)
                                        .hint_text("Completo (ej: 5)")
                                        .desired_width(120.0),
                                );
                            });

                            ui.add_space(8.0);

                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Velocidad:").size(13.0));
                                ui.add(
                                    egui::Slider::new(&mut self.speed, 0.5..=3.0)
                                        .step_by(0.1)
                                        .suffix("x"),
                                );
                                ui.add_space(12.0);
                                ui.checkbox(&mut self.loop_infinite, "Repetir en bucle infinito");
                            });
                        });
                    });

                    ui.add_space(14.0);

                    // Botón principal
                    ui.horizontal(|ui| {
                        if self.is_running() {
                            if ui
                                .add_sized(
                                    Vec2::new(ui.available_width(), 40.0),
                                    egui::Button::new(
                                        RichText::new("Cancelar conversión")
                                            .strong()
                                            .size(15.0)
                                            .color(Color32::WHITE),
                                    )
                                    .fill(Color32::from_rgb(185, 58, 58)),
                                )
                                .clicked()
                                && let Some(flag) = &self.cancel_flag
                            {
                                flag.store(true, Ordering::Relaxed);
                            }
                        } else {
                            let can_convert = !self.input_path.trim().is_empty();
                            if ui
                                .add_enabled(
                                    can_convert,
                                    egui::Button::new(
                                        RichText::new("Convertir a GIF")
                                            .strong()
                                            .size(15.0)
                                            .color(Color32::from_rgb(12, 18, 22)),
                                    )
                                    .min_size(Vec2::new(ui.available_width(), 40.0))
                                    .fill(if can_convert {
                                        ACCENT
                                    } else {
                                        Color32::from_rgb(60, 70, 78)
                                    }),
                                )
                                .clicked()
                            {
                                self.start_conversion(&ctx);
                            }
                        }
                    });

                    ui.add_space(12.0);

                    // Área de estado / resultado
                    match &self.status {
                        AppStatus::Idle => {}
                        AppStatus::Running { message, progress } => {
                            card_frame().show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(RichText::new(message).size(13.0).color(Color32::WHITE));
                                });
                                ui.add_space(6.0);
                                if let Some(p) = *progress {
                                    ui.add(
                                        egui::ProgressBar::new(p)
                                            .show_percentage()
                                            .animate(true),
                                    );
                                } else {
                                    ui.add(egui::ProgressBar::new(0.25).animate(true));
                                }
                            });
                        }
                        AppStatus::Success(res) => {
                            egui::Frame::new()
                                .fill(Color32::from_rgb(20, 42, 36))
                                .stroke(Stroke::new(1.0, SUCCESS))
                                .corner_radius(CornerRadius::same(10))
                                .inner_margin(Margin::same(14))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "¡GIF creado en {:.1}s!  ·  Tamaño: {}",
                                            res.elapsed_secs,
                                            format_bytes(res.output_size_bytes)
                                        ))
                                        .strong()
                                        .size(14.0)
                                        .color(SUCCESS),
                                    );
                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new(res.output.display().to_string())
                                            .size(12.0)
                                            .color(Color32::from_rgb(210, 225, 220)),
                                    );
                                    ui.add_space(8.0);
                                    ui.horizontal(|ui| {
                                        if ui.button("Abrir GIF").clicked() {
                                            let _ = open_file_default(&res.output);
                                        }
                                        if ui.button("Mostrar en carpeta").clicked() {
                                            let _ = reveal_in_explorer(&res.output);
                                        }
                                    });
                                });
                        }
                        AppStatus::Error(err) => {
                            egui::Frame::new()
                                .fill(Color32::from_rgb(46, 22, 24))
                                .stroke(Stroke::new(1.0, DANGER))
                                .corner_radius(CornerRadius::same(10))
                                .inner_margin(Margin::same(14))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("Error en la conversión")
                                            .strong()
                                            .size(14.0)
                                            .color(DANGER),
                                    );
                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new(err)
                                            .size(12.0)
                                            .color(Color32::from_rgb(245, 210, 210)),
                                    );
                                });
                        }
                    }
                });
            });

        // Indicador visual al arrastrar un archivo sobre la ventana
        if hovering_file {
            let screen_rect = ctx.content_rect();
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                ui.scope_id().with("drop_overlay"),
            ));
            painter.rect_filled(
                screen_rect,
                CornerRadius::ZERO,
                Color32::from_rgba_unmultiplied(15, 25, 30, 210),
            );
            painter.rect_stroke(
                screen_rect.shrink(16.0),
                CornerRadius::same(14),
                Stroke::new(2.0, ACCENT),
                egui::StrokeKind::Inside,
            );
            painter.text(
                screen_rect.center(),
                egui::Align2::CENTER_CENTER,
                "Suelta tu video aquí",
                egui::FontId::proportional(24.0),
                Color32::WHITE,
            );
        }
    }
}

fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(CARD_BG)
        .stroke(Stroke::new(1.0, CARD_BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(14))
}

fn open_file_default(path: &Path) -> Result<()> {
    #[cfg(target_os = "windows")]
    {
        Command::new("cmd")
            .args(["/C", "start", "", &path.display().to_string()])
            .spawn()?;
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg(path).spawn()?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open").arg(path).spawn()?;
    }
    Ok(())
}

fn reveal_in_explorer(path: &Path) -> Result<()> {
    #[cfg(target_os = "windows")]
    {
        let arg = format!("/select,{}", path.display());
        Command::new("explorer").arg(arg).spawn()?;
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open").args(["-R"]).arg(path).spawn()?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(parent) = path.parent() {
            Command::new("xdg-open").arg(parent).spawn()?;
        }
    }
    Ok(())
}

pub fn run_gui(initial_input: Option<PathBuf>) -> Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Video a GIF")
            .with_inner_size([620.0, 580.0])
            .with_min_inner_size([520.0, 500.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };

    eframe::run_native(
        "Video a GIF",
        options,
        Box::new(move |cc| {
            let mut visuals = egui::Visuals::dark();
            visuals.selection.bg_fill = ACCENT;
            visuals.selection.stroke = Stroke::new(1.0, Color32::from_rgb(10, 20, 22));
            cc.egui_ctx.set_visuals(visuals);
            Ok(Box::new(VideoAGifApp::new(initial_input)))
        }),
    )
    .map_err(|e| anyhow!("No se pudo iniciar la interfaz gráfica: {e}"))
}
