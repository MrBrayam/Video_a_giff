use crate::converter::{
    ConversionOptions, LoopMode, ProgressUpdate, QualityPreset, convert_video_to_gif,
    default_output_path, format_bytes, parse_time_to_seconds,
};
use anyhow::Result;
use clap::{Parser, ValueEnum};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliQuality {
    Alta,
    Media,
    Ligera,
}

impl From<CliQuality> for QualityPreset {
    fn from(value: CliQuality) -> Self {
        match value {
            CliQuality::Alta => QualityPreset::Alta,
            CliQuality::Media => QualityPreset::Media,
            CliQuality::Ligera => QualityPreset::Ligera,
        }
    }
}

/// Convierte archivos de video (MP4, MOV, MKV, WebM, AVI, etc.) a formato GIF de alta calidad.
///
/// Si se ejecuta sin argumentos, abre la interfaz gráfica de escritorio.
#[derive(Debug, Parser)]
#[command(name = "video_a_gif", version, about, long_about = None)]
pub struct CliArgs {
    /// Ruta del archivo de video de entrada. Si se omite, se abre la interfaz gráfica.
    pub input: Option<PathBuf>,

    /// Ruta del archivo .gif de salida (por defecto usa el mismo nombre del video).
    #[arg(short, long)]
    pub output: Option<PathBuf>,

    /// Cuadros por segundo del GIF (1 a 60).
    #[arg(long, default_value_t = 15)]
    pub fps: u32,

    /// Ancho en píxeles (0 = mantener resolución original). La altura se ajusta proporcionalmente.
    #[arg(short = 'w', long = "width", default_value_t = 480)]
    pub width: u32,

    /// Tiempo de inicio para recortar (ej: 5, 12.5, 00:05, 01:02:03).
    #[arg(short = 's', long = "start")]
    pub start: Option<String>,

    /// Duración del fragmento en segundos o MM:SS (ej: 4, 00:06.5).
    #[arg(short = 't', long = "duration")]
    pub duration: Option<String>,

    /// Multiplicador de velocidad (1.0 = normal, 2.0 = doble de rápido, 0.5 = cámara lenta).
    #[arg(long, default_value_t = 1.0)]
    pub speed: f32,

    /// Nivel de calidad de paleta y dithering.
    #[arg(short = 'q', long, value_enum, default_value_t = CliQuality::Media)]
    pub quality: CliQuality,

    /// Número de repeticiones: 0 = infinito, -1 = reproducir una sola vez, N = repetir N veces.
    #[arg(long = "loop", default_value_t = 0)]
    pub loop_count: i32,

    /// No sobrescribir si el archivo de salida ya existe.
    #[arg(long)]
    pub no_overwrite: bool,

    /// Forzar la apertura de la interfaz gráfica (incluso si se pasa un archivo de entrada).
    #[arg(long)]
    pub gui: bool,
}

pub fn run_cli(args: CliArgs) -> Result<()> {
    let input = args
        .input
        .expect("run_cli solo debe llamarse cuando existe un archivo de entrada");

    let output = args.output.unwrap_or_else(|| default_output_path(&input));
    let start_seconds = match args.start.as_deref() {
        Some(s) => Some(parse_time_to_seconds(s)?),
        None => None,
    };
    let duration_seconds = match args.duration.as_deref() {
        Some(d) => Some(parse_time_to_seconds(d)?),
        None => None,
    };

    let loop_mode = match args.loop_count {
        n if n < 0 => LoopMode::UnaVez,
        0 => LoopMode::Infinito,
        n => LoopMode::Veces(n as u32),
    };

    let opts = ConversionOptions {
        input: input.clone(),
        output: output.clone(),
        fps: args.fps,
        width: if args.width == 0 {
            None
        } else {
            Some(args.width)
        },
        start_seconds,
        duration_seconds,
        speed: args.speed,
        quality: args.quality.into(),
        loop_mode,
        overwrite: !args.no_overwrite,
    };

    println!("Entrada : {}", opts.input.display());
    println!("Salida  : {}", opts.output.display());
    println!(
        "Ajustes : {} FPS | Ancho: {} | Calidad: {} | Velocidad: {:.2}x",
        opts.fps,
        opts.width
            .map(|w| format!("{w}px"))
            .unwrap_or_else(|| "Original".to_string()),
        opts.quality.label(),
        opts.speed,
    );

    let cancel = Arc::new(AtomicBool::new(false));
    let mut printed_progress = false;

    let result = convert_video_to_gif(&opts, cancel, |update| match update {
        ProgressUpdate::DownloadingFfmpeg {
            downloaded_bytes,
            total_bytes,
        } => {
            printed_progress = true;
            if total_bytes > 0 {
                let pct = (downloaded_bytes as f64 / total_bytes as f64) * 100.0;
                print!(
                    "\rDescargando FFmpeg (primera vez): {:5.1}% ({} / {})   ",
                    pct,
                    format_bytes(downloaded_bytes),
                    format_bytes(total_bytes)
                );
            } else {
                print!(
                    "\rDescargando FFmpeg (primera vez): {}   ",
                    format_bytes(downloaded_bytes)
                );
            }
            let _ = io::stdout().flush();
        }
        ProgressUpdate::UnpackingFfmpeg => {
            if printed_progress {
                println!();
                printed_progress = false;
            }
            println!("Descomprimiendo FFmpeg...");
        }
        ProgressUpdate::Probing => {
            if printed_progress {
                println!();
                printed_progress = false;
            }
            println!("Analizando video y generando paleta optimizada...");
        }
        ProgressUpdate::Converting {
            progress,
            frame,
            current_time,
            speed,
        } => {
            printed_progress = true;
            if let Some(p) = progress {
                print!(
                    "\rConvirtiendo: {:5.1}% | Frame: {:>5} | Tiempo: {} | Vel: {:.2}x   ",
                    p * 100.0,
                    frame,
                    current_time,
                    speed
                );
            } else {
                print!(
                    "\rConvirtiendo... | Frame: {:>5} | Tiempo: {} | Vel: {:.2}x   ",
                    frame, current_time, speed
                );
            }
            let _ = io::stdout().flush();
        }
    })?;

    if printed_progress {
        println!();
    }

    println!(
        "¡Listo! GIF creado en {:.1}s -> {} ({})",
        result.elapsed_secs,
        result.output.display(),
        format_bytes(result.output_size_bytes)
    );

    Ok(())
}
