use anyhow::{Context, Result, anyhow, bail};
use ffmpeg_sidecar::command::{FfmpegCommand, ffmpeg_is_installed};
use ffmpeg_sidecar::download::{
    FfmpegDownloadProgressEvent, download_ffmpeg_package_with_progress, ffmpeg_download_url,
    unpack_ffmpeg_without_extras,
};
use ffmpeg_sidecar::event::{FfmpegEvent, LogLevel};
use ffmpeg_sidecar::paths::sidecar_dir;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Preajustes de calidad para la paleta de colores y el tramado (dithering) del GIF.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QualityPreset {
    /// Máxima fidelidad de color (256 colores, sierra2_4a).
    Alta,
    /// Equilibrio entre calidad visual y peso del archivo (192 colores, bayer 3).
    Media,
    /// Archivo más liviano ideal para mensajería/web (128 colores, bayer 5).
    Ligera,
}

impl QualityPreset {
    pub const ALL: [QualityPreset; 3] = [
        QualityPreset::Alta,
        QualityPreset::Media,
        QualityPreset::Ligera,
    ];

    pub fn label(self) -> &'static str {
        match self {
            QualityPreset::Alta => "Alta (mejor color)",
            QualityPreset::Media => "Media (equilibrada)",
            QualityPreset::Ligera => "Ligera (menor peso)",
        }
    }

    pub fn max_colors(self) -> u16 {
        match self {
            QualityPreset::Alta => 256,
            QualityPreset::Media => 192,
            QualityPreset::Ligera => 128,
        }
    }

    pub fn stats_mode(self) -> &'static str {
        match self {
            QualityPreset::Alta | QualityPreset::Media => "diff",
            QualityPreset::Ligera => "full",
        }
    }

    pub fn dither(self) -> &'static str {
        match self {
            QualityPreset::Alta => "sierra2_4a",
            QualityPreset::Media => "bayer:bayer_scale=3",
            QualityPreset::Ligera => "bayer:bayer_scale=5",
        }
    }
}

/// Comportamiento de repetición del GIF.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopMode {
    /// Bucle infinito (`-loop 0`).
    Infinito,
    /// Se reproduce una sola vez sin repetir (`-loop -1`).
    UnaVez,
    /// Se repite un número específico de veces (`-loop N`).
    Veces(u32),
}

impl LoopMode {
    pub fn ffmpeg_value(self) -> i64 {
        match self {
            LoopMode::Infinito => 0,
            LoopMode::UnaVez => -1,
            LoopMode::Veces(n) => i64::from(n),
        }
    }
}

/// Opciones de conversión de video a GIF.
#[derive(Debug, Clone)]
pub struct ConversionOptions {
    pub input: PathBuf,
    pub output: PathBuf,
    pub fps: u32,
    /// Ancho en píxeles (`None` conserva la resolución original). La altura se calcula proporcionalmente.
    pub width: Option<u32>,
    /// Segundo inicial para recortar (`-ss`).
    pub start_seconds: Option<f64>,
    /// Duración en segundos del fragmento a convertir (`-t`).
    pub duration_seconds: Option<f64>,
    /// Multiplicador de velocidad (1.0 = normal, 2.0 = doble de rápido, 0.5 = cámara lenta).
    pub speed: f32,
    pub quality: QualityPreset,
    pub loop_mode: LoopMode,
    pub overwrite: bool,
}

#[cfg(test)]
impl ConversionOptions {
    pub fn with_defaults(input: PathBuf) -> Self {
        let output = default_output_path(&input);
        Self {
            input,
            output,
            fps: 15,
            width: Some(480),
            start_seconds: None,
            duration_seconds: None,
            speed: 1.0,
            quality: QualityPreset::Media,
            loop_mode: LoopMode::Infinito,
            overwrite: true,
        }
    }
}

/// Metadatos básicos detectados del video de entrada.
#[derive(Debug, Clone, Default)]
pub struct VideoInfo {
    pub duration_secs: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f32>,
    pub file_size_bytes: u64,
}

/// Eventos de progreso emitidos durante la conversión.
#[derive(Debug, Clone)]
pub enum ProgressUpdate {
    DownloadingFfmpeg {
        downloaded_bytes: u64,
        total_bytes: u64,
    },
    UnpackingFfmpeg,
    Probing,
    Converting {
        /// Progreso estimado entre `0.0` y `1.0`.
        progress: Option<f32>,
        frame: u32,
        current_time: String,
        speed: f32,
    },
}

/// Resultado exitoso de la conversión.
#[derive(Debug, Clone)]
pub struct ConversionResult {
    pub output: PathBuf,
    pub output_size_bytes: u64,
    pub elapsed_secs: f64,
}

/// Verifica si FFmpeg está disponible; si no, lo descarga automáticamente desde un mirror rápido.
pub fn ensure_ffmpeg<F>(mut on_progress: F) -> Result<()>
where
    F: FnMut(ProgressUpdate),
{
    if ffmpeg_is_installed() {
        return Ok(());
    }

    let destination = sidecar_dir().context("No se pudo determinar la carpeta del ejecutable")?;

    let mut urls: Vec<&str> = Vec::new();
    #[cfg(target_os = "windows")]
    urls.push(
        "https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-essentials_build.zip",
    );
    if let Ok(default_url) = ffmpeg_download_url()
        && !urls.contains(&default_url)
    {
        urls.push(default_url);
    }

    let mut last_err = None;
    let mut archive_path = None;

    for url in urls {
        let last_emit = Cell::new(Instant::now() - Duration::from_secs(1));
        let cb = std::cell::RefCell::new(&mut on_progress);
        (cb.borrow_mut())(ProgressUpdate::DownloadingFfmpeg {
            downloaded_bytes: 0,
            total_bytes: 0,
        });

        match download_ffmpeg_package_with_progress(url, &destination, |event| match event {
            FfmpegDownloadProgressEvent::Downloading {
                total_bytes,
                downloaded_bytes,
            } => {
                let now = Instant::now();
                if now.duration_since(last_emit.get()) >= Duration::from_millis(150)
                    || (total_bytes > 0 && downloaded_bytes >= total_bytes)
                {
                    last_emit.set(now);
                    (cb.borrow_mut())(ProgressUpdate::DownloadingFfmpeg {
                        downloaded_bytes,
                        total_bytes,
                    });
                }
            }
            _ => {}
        }) {
            Ok(path) => {
                archive_path = Some(path);
                break;
            }
            Err(err) => {
                last_err = Some(err);
            }
        }
    }

    let archive_path = match archive_path {
        Some(p) => p,
        None => {
            let detail = last_err
                .map(|e| format!(": {e}"))
                .unwrap_or_default();
            bail!(
                "No se pudo descargar FFmpeg automáticamente{detail}. Verifica tu conexión o instala FFmpeg en el PATH."
            );
        }
    };

    on_progress(ProgressUpdate::UnpackingFfmpeg);
    unpack_ffmpeg_without_extras(&archive_path, &destination)
        .context("No se pudo descomprimir el paquete descargado de FFmpeg")?;

    if !ffmpeg_is_installed() {
        bail!("FFmpeg se descargó pero no se pudo ejecutar correctamente.");
    }
    Ok(())
}

/// Construye la cadena de filtros `-vf` con generación de paleta optimizada.
pub fn build_filtergraph(opts: &ConversionOptions) -> String {
    let mut chain: Vec<String> = Vec::new();

    if (opts.speed - 1.0).abs() > 0.01 {
        chain.push(format!("setpts=PTS/{:.3}", opts.speed));
    }

    chain.push(format!("fps={}", opts.fps));

    if let Some(width) = opts.width {
        chain.push(format!("scale={width}:-1:flags=lanczos"));
    }

    let palette = format!(
        "split[s0][s1];[s0]palettegen=max_colors={}:stats_mode={}[p];[s1][p]paletteuse=dither={}",
        opts.quality.max_colors(),
        opts.quality.stats_mode(),
        opts.quality.dither(),
    );
    chain.push(palette);

    chain.join(",")
}

/// Obtiene duración, resolución y FPS de un archivo de video usando FFmpeg.
pub fn probe_video(path: &Path) -> Result<VideoInfo> {
    if !path.exists() {
        bail!("El archivo no existe: {}", path.display());
    }

    let file_size_bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let mut info = VideoInfo {
        file_size_bytes,
        ..Default::default()
    };

    if !ffmpeg_is_installed() {
        return Ok(info);
    }

    let mut child = FfmpegCommand::new()
        .input(path)
        .spawn()
        .context("No se pudo iniciar FFmpeg para inspeccionar el video")?;

    if let Ok(iter) = child.iter() {
        for event in iter {
            match event {
                FfmpegEvent::ParsedDuration(d) => {
                    if d.duration > 0.0 {
                        info.duration_secs = Some(d.duration);
                    }
                }
                FfmpegEvent::ParsedInputStream(stream) => {
                    if let Some(video) = stream.video_data()
                        && info.width.is_none()
                    {
                        info.width = Some(video.width);
                        info.height = Some(video.height);
                        if video.fps > 0.0 {
                            info.fps = Some(video.fps);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    let _ = child.wait();
    Ok(info)
}

/// Convierte un archivo de video a formato GIF (sin audio).
pub fn convert_video_to_gif<F>(
    opts: &ConversionOptions,
    cancel: Arc<AtomicBool>,
    mut on_progress: F,
) -> Result<ConversionResult>
where
    F: FnMut(ProgressUpdate),
{
    let started = Instant::now();

    if !opts.input.exists() {
        bail!("No se encontró el video de entrada: {}", opts.input.display());
    }
    if opts.fps == 0 || opts.fps > 60 {
        bail!("Los FPS deben estar entre 1 y 60 (valor recibido: {}).", opts.fps);
    }
    if !(0.25..=8.0).contains(&opts.speed) {
        bail!("La velocidad debe estar entre 0.25x y 8.0x.");
    }
    if let Some(w) = opts.width
        && w < 32
    {
        bail!("El ancho mínimo permitido es 32 px.");
    }

    if let Some(parent) = opts.output.parent()
        && !parent.as_os_str().is_empty()
        && !parent.exists()
    {
        std::fs::create_dir_all(parent).with_context(|| {
            format!(
                "No se pudo crear la carpeta de salida: {}",
                parent.display()
            )
        })?;
    }

    ensure_ffmpeg(&mut on_progress)?;

    if cancel.load(Ordering::Relaxed) {
        bail!("Conversión cancelada por el usuario.");
    }

    on_progress(ProgressUpdate::Probing);
    let probed = probe_video(&opts.input).unwrap_or_default();

    let start = opts.start_seconds.unwrap_or(0.0).max(0.0);
    let source_span = match (opts.duration_seconds, probed.duration_secs) {
        (Some(d), Some(total)) => Some(d.min((total - start).max(0.1))),
        (Some(d), None) => Some(d),
        (None, Some(total)) => Some((total - start).max(0.1)),
        (None, None) => None,
    };
    let expected_out_secs = source_span.map(|s| (s / f64::from(opts.speed)).max(0.1));

    let filtergraph = build_filtergraph(opts);

    let mut cmd = FfmpegCommand::new();
    if opts.overwrite {
        cmd.overwrite();
    } else {
        cmd.no_overwrite();
    }

    if let Some(start_s) = opts.start_seconds
        && start_s > 0.0
    {
        cmd.args(["-ss", &format!("{start_s:.3}")]);
    }

    cmd.input(&opts.input);

    if let Some(dur_s) = opts.duration_seconds
        && dur_s > 0.0
    {
        cmd.args(["-t", &format!("{dur_s:.3}")]);
    }

    // Descartamos el audio explícitamente (GIF no soporta audio).
    cmd.args(["-an"]);
    cmd.args(["-vf", &filtergraph]);
    cmd.args(["-loop", &opts.loop_mode.ffmpeg_value().to_string()]);
    cmd.output(&opts.output);

    let mut child = cmd
        .spawn()
        .context("No se pudo iniciar FFmpeg para realizar la conversión")?;

    let mut error_logs: Vec<String> = Vec::new();
    let mut was_cancelled = false;

    {
        let iter = child
            .iter()
            .context("No se pudo leer la salida de progreso de FFmpeg")?;

        for event in iter {
            if cancel.load(Ordering::Relaxed) {
                was_cancelled = true;
                break;
            }

            match event {
                FfmpegEvent::Progress(p) => {
                    let progress = expected_out_secs.and_then(|total| {
                        parse_time_to_seconds(&p.time)
                            .ok()
                            .map(|cur| ((cur / total) as f32).clamp(0.0, 0.99))
                    });
                    on_progress(ProgressUpdate::Converting {
                        progress,
                        frame: p.frame,
                        current_time: p.time,
                        speed: p.speed,
                    });
                }
                FfmpegEvent::Log(LogLevel::Error | LogLevel::Fatal, msg) => {
                    error_logs.push(msg);
                }
                FfmpegEvent::Error(msg) => {
                    error_logs.push(msg);
                }
                _ => {}
            }
        }
    }

    if was_cancelled {
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_file(&opts.output);
        bail!("Conversión cancelada por el usuario.");
    }

    let status = child
        .wait()
        .context("Error esperando la finalización de FFmpeg")?;

    if !status.success() {
        let detail = if error_logs.is_empty() {
            format!("FFmpeg terminó con código de salida {status}.")
        } else {
            error_logs.join("\n")
        };
        bail!("Falló la conversión a GIF:\n{detail}");
    }

    let output_size_bytes = std::fs::metadata(&opts.output)
        .with_context(|| {
            format!(
                "FFmpeg terminó pero no se encontró el archivo generado: {}",
                opts.output.display()
            )
        })?
        .len();

    Ok(ConversionResult {
        output: opts.output.clone(),
        output_size_bytes,
        elapsed_secs: started.elapsed().as_secs_f64(),
    })
}

/// Calcula la ruta de salida `.gif` por defecto a partir del video de entrada.
pub fn default_output_path(input: &Path) -> PathBuf {
    let is_already_gif = input
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("gif"));

    if is_already_gif {
        let stem = input
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("salida");
        input.with_file_name(format!("{stem}_convertido.gif"))
    } else {
        input.with_extension("gif")
    }
}

/// Parsea una marca de tiempo en segundos (`"12.5"`, `"01:30"`, `"00:01:23.45"`).
pub fn parse_time_to_seconds(input: &str) -> Result<f64> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        bail!("El tiempo está vacío.");
    }

    let parts: Vec<&str> = trimmed.split(':').collect();
    let seconds = match parts.as_slice() {
        [s] => s
            .parse::<f64>()
            .map_err(|_| anyhow!("Tiempo inválido: '{trimmed}'. Usa segundos o MM:SS / HH:MM:SS."))?,
        [m, s] => {
            let mins: f64 = m
                .parse()
                .map_err(|_| anyhow!("Minutos inválidos en '{trimmed}'."))?;
            let secs: f64 = s
                .parse()
                .map_err(|_| anyhow!("Segundos inválidos en '{trimmed}'."))?;
            mins * 60.0 + secs
        }
        [h, m, s] => {
            let hours: f64 = h
                .parse()
                .map_err(|_| anyhow!("Horas inválidas en '{trimmed}'."))?;
            let mins: f64 = m
                .parse()
                .map_err(|_| anyhow!("Minutos inválidos en '{trimmed}'."))?;
            let secs: f64 = s
                .parse()
                .map_err(|_| anyhow!("Segundos inválidos en '{trimmed}'."))?;
            hours * 3600.0 + mins * 60.0 + secs
        }
        _ => bail!("Formato de tiempo inválido: '{trimmed}'. Usa segundos, MM:SS o HH:MM:SS."),
    };

    if !seconds.is_finite() || seconds < 0.0 {
        bail!("El tiempo no puede ser negativo: '{trimmed}'.");
    }

    Ok(seconds)
}

/// Formatea segundos en formato legible (`MM:SS.d` o `HH:MM:SS`).
pub fn format_duration(secs: f64) -> String {
    let total = secs.max(0.0);
    let hours = (total / 3600.0).floor() as u64;
    let mins = ((total % 3600.0) / 60.0).floor() as u64;
    let rem_secs = total % 60.0;
    if hours > 0 {
        format!("{hours:02}:{mins:02}:{rem_secs:04.1}")
    } else {
        format!("{mins:02}:{rem_secs:04.1}")
    }
}

/// Formatea un tamaño en bytes a KB/MB/GB legible.
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;

    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_time_formats() {
        assert!((parse_time_to_seconds("15").unwrap() - 15.0).abs() < 1e-6);
        assert!((parse_time_to_seconds("12.5").unwrap() - 12.5).abs() < 1e-6);
        assert!((parse_time_to_seconds("01:30").unwrap() - 90.0).abs() < 1e-6);
        assert!((parse_time_to_seconds("01:02:03.5").unwrap() - 3723.5).abs() < 1e-6);
        assert!(parse_time_to_seconds("-5").is_err());
        assert!(parse_time_to_seconds("abc").is_err());
    }

    #[test]
    fn builds_expected_filtergraph() {
        let mut opts = ConversionOptions::with_defaults(PathBuf::from("clip.mp4"));
        opts.fps = 12;
        opts.width = Some(640);
        opts.quality = QualityPreset::Alta;
        let vf = build_filtergraph(&opts);
        assert!(vf.starts_with("fps=12,scale=640:-1:flags=lanczos,split[s0][s1]"));
        assert!(vf.contains("max_colors=256"));
        assert!(vf.contains("dither=sierra2_4a"));

        opts.speed = 2.0;
        opts.width = None;
        let vf_fast = build_filtergraph(&opts);
        assert!(vf_fast.starts_with("setpts=PTS/2.000,fps=12,split[s0][s1]"));
    }

    #[test]
    fn computes_default_output_path() {
        assert_eq!(
            default_output_path(Path::new("C:/videos/demo.mp4")),
            PathBuf::from("C:/videos/demo.gif")
        );
        assert_eq!(
            default_output_path(Path::new("C:/videos/demo.gif")),
            PathBuf::from("C:/videos/demo_convertido.gif")
        );
    }
}
