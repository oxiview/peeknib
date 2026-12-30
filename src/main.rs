//! PeekNib native desktop entry point.
#![forbid(unsafe_code)]
mod app;
mod appearance;
mod assistant;
mod bindings;
mod canvas;
mod field;
mod finder;
mod preview;
mod reuse;
mod source;
mod stats;
mod ui;
mod writing;
use app::App;
use appearance::{Skin, ViewMode};
use clap::{Parser, ValueEnum};
use oxiview::{PixelSize, WindowAttributes};
use source::{Request, Target};
use std::{
    fs,
    io::{self, IsTerminal},
    path::PathBuf,
    process::ExitCode,
    time::Duration,
};
const INITIAL_SIZE: oxiview::Size = oxiview::Size::new(1200., 810.);

#[derive(Clone, Copy, ValueEnum)]
enum Theme {
    Auto,
    Light,
    Dark,
}

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// File, manuscript folder, or - for standard input
    path: Option<PathBuf>,
    /// Override the format using an extension, e.g. md, json, diff, csv, rs
    #[arg(short, long)]
    format: Option<String>,
    /// Replace the preview in another --reuse instance (Unix)
    #[arg(long, conflicts_with = "snapshot")]
    reuse: bool,
    /// Turn off automatic refresh on file changes
    #[arg(long)]
    no_watch: bool,
    /// External editor command, with optional {line} and {file} placeholders
    #[arg(long)]
    editor: Option<String>,
    /// Opt-in writing command (reads prompt from stdin, streams plain UTF-8 on stdout)
    #[arg(long)]
    assistant: Option<String>,
    /// Use standard editing and reading keys for this launch
    #[arg(long, conflicts_with = "vim")]
    no_vim: bool,
    /// Enable Vim for this launch even when disabled in preferences
    #[arg(long)]
    vim: bool,
    /// Select a visual skin for this launch (A = porcelain, C = islet)
    #[arg(long, value_enum)]
    skin: Option<Skin>,
    /// Open in reading, writing, or live source/preview mode
    #[arg(long, value_enum, default_value = "read")]
    view: ViewMode,
    #[arg(long, value_enum, default_value = "auto")]
    theme: Theme,
    /// Override light and dark color tokens using a TOML file
    #[arg(long)]
    palette: Option<PathBuf>,
    /// Render a single frame to a new PNG instead of opening a window
    #[arg(long, value_name = "PNG")]
    snapshot: Option<PathBuf>,
}
fn run(cli: Cli) -> Result<(), Box<dyn std::error::Error>> {
    let format = cli
        .format
        .map(|s| s.trim_start_matches('.').to_ascii_lowercase());
    let target = match cli.path {
        Some(p) if p.as_os_str() != "-" => Target {
            format,
            ..Target::file(std::path::absolute(p)?)
        },
        None if io::stdin().is_terminal() => Target::default(),
        path => {
            let t = Target::stdin(io::stdin().lock(), format)?;
            if path.is_none() && t.path.metadata()?.len() == 0 {
                Target::default()
            } else {
                t
            }
        }
    };
    let server = if cli.reuse {
        let Some(s) = reuse::start(&target)? else {
            return Ok(());
        };
        Some(s)
    } else {
        None
    };
    let palettes = if let Some(file) = cli.palette {
        if file.metadata()?.len() > 65536 {
            return Err("Palette file exceeds 64 KiB".into());
        }
        Some(canvas::Palette::import(&fs::read_to_string(file)?)?)
    } else {
        None
    };
    #[cfg(target_os = "macos")]
    let (tx, rx) = std::sync::mpsc::channel();
    #[cfg(target_os = "macos")]
    let (files, documents) = std::sync::mpsc::channel();
    #[cfg(target_os = "macos")]
    let wake = std::sync::Arc::new(std::sync::OnceLock::<oxiview::desktop::WindowWaker>::new());
    #[cfg(target_os = "macos")]
    let signal = wake.clone();
    #[cfg(target_os = "macos")]
    let document_signal = wake.clone();
    let setup = move || {
        let mut app = App::default();
        app.keys.vim = cli.vim || (!cli.no_vim && appearance::preferred_vim());
        #[cfg(target_os = "macos")]
        {
            app.documents = Some(documents);
            app.keys.flags = Some(rx);
            app.keys.wake = wake;
        }
        app.req = Request {
            target,
            ..Default::default()
        };
        app.skin = cli.skin.unwrap_or_else(appearance::preferred_skin);
        app.view.skin = app.skin;
        app.initial_mode = Some(cli.view);
        app.editor = cli.editor;
        app.desk.command = cli.assistant;
        app.watch = !cli.no_watch;
        app.dark = matches!(cli.theme, Theme::Dark);
        app.fixed_theme = !matches!(cli.theme, Theme::Auto);
        app.server = server;
        if let Some(pair) = palettes {
            app.palettes = pair;
        }
        app
    };
    if let Some(path) = cli.snapshot {
        let mut app = setup();
        if !app.req.target.path.as_os_str().is_empty() {
            let doc = source::load(&app.req)?;
            app.req.target = doc.target.clone();
            app.view.install(doc, true, 0);
            app.set_mode(cli.view)?;
        }
        if cli.view != app.mode {
            return Err(format!("Cannot render {:?} · {}", cli.view, app.notice).into());
        }
        let scene = app.scene(1.)?;
        let size = PixelSize {
            width: app.size.width() as u32,
            height: app.size.height() as u32,
        };
        let image = oxiview::headless::render_headless_scene(&scene, size)?;
        let mut png = png::Encoder::new(fs::File::create_new(path)?, size.width, size.height);
        png.set_color(png::ColorType::Rgba);
        let mut writer = png.write_header()?;
        writer.write_image_data(image.pixels())?;
        writer.finish()?;
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    let _documents = peeknib_modifiers::DocumentEvents::install(files, move || {
        // Initial open events can precede the window. The first event drains them.
        if let Some(waker) = document_signal.get() {
            let _ = waker.wake();
        }
    })?;
    #[cfg(target_os = "macos")]
    let _monitor = peeknib_modifiers::Monitor::install(move |meta, control, alt, shift| {
        let flags = oxiview::desktop::KeyModifiers {
            meta,
            control,
            alt,
            shift,
        };
        if tx.send(flags).is_ok()
            && let Some(w) = signal.get()
        {
            let _ = w.wake();
        }
    });
    oxiview::run_app(
        WindowAttributes {
            title: "PeekNib".into(),
            logical_size: INITIAL_SIZE,
            resize_timeout: Duration::from_millis(300),
        },
        move |_| Ok(setup()),
    )?;
    Ok(())
}
fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("peeknib: {e}");
            ExitCode::FAILURE
        }
    }
}
