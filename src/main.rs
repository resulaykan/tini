// Yayın derlemesinde arkada boş bir konsol penceresi açılmasın.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod alarm;
mod api;
mod app;
mod autostart;
mod covers;
mod discord;
mod equalizer;
mod feed;
mod flyout;
mod fonts;
mod gpu;
mod icons;
mod limiter;
mod links;
mod login;
mod loudness;
mod lyrics;
mod media;
mod memory;
mod mixes;
mod parse;
mod player;
mod raster;
mod repair;
mod resolver;
mod session;
mod settings;
mod shell;
mod solver;
mod spectrum;
mod stats;
mod stream;
mod tempo;
mod theme;
mod translate;
mod tray;
mod ui;
mod update;

use std::process::ExitCode;
use std::time::Duration;

use winit::window::Icon;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1).peekable();
    if let Some(flag) = args.next_if(|arg| [login::FLAG, login::QUIET_FLAG].contains(&arg.as_str())) {
        let Some(profile) = args.next() else { return ExitCode::FAILURE };
        return login::run(profile.into(), flag == login::QUIET_FLAG);
    }
    if args.next_if_eq(update::TELL_VERSION).is_some() {
        println!("{}", update::VERSION);
        return ExitCode::SUCCESS;
    }
    if args.next_if_eq(update::RESTARTED).is_some() {
        update::wait_for_old();
    }
    let quiet = args.next_if_eq(autostart::QUIET).is_some();
    if quiet && tray::is_running() {
        return ExitCode::SUCCESS; // zaten açık; Windows'un isteğiyle öne atlamasın
    }
    // `tini daft punk` doğrudan o aramayla açılır.
    let query = args.collect::<Vec<_>>().join(" ");
    if query.is_empty() && tray::wake_running() {
        return ExitCode::SUCCESS; // zaten açık, belki de saatin yanında bekliyor
    }
    match run_app(query, quiet) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn run_app(query: String, quiet: bool) -> Result<(), String> {
    let options = shell::Options {
        title: "Tını",
        size: [1180.0, 740.0],
        min_size: [980.0, 560.0],
        icon: icon(),
        quiet,
    };
    shell::run(options, |ctx| app::App::new(ctx, query))
}

pub fn http_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_per_read(Some(Duration::from_secs(15)))
        // Bağlantı açık kalsın; yeniden kurmak her seferinde ~0,1 sn kaybettiriyor.
        .max_idle_age(Duration::from_secs(120))
        .build()
        .into()
}

/// Dosya taşımamak için simgeyi kodla çiziyoruz: kırmızı yuvarlakta üç ses çubuğu.
fn icon() -> Option<Icon> {
    Icon::from_rgba(icon_pixels(64), 64, 64).ok()
}

/// Simge, istenen boyda; her pikseli kırmızı, yeşil, mavi, saydamlık.
fn icon_pixels(size: u32) -> Vec<u8> {
    /// Çubuğun ortası ve yarı yüksekliği, simgenin boyuna oranla.
    const BARS: [(f32, f32); 3] = [(0.328, 0.14), (0.5, 0.25), (0.672, 0.19)];
    let size = size as f32;
    // Pikselin ne kadarı şeklin içinde? Kenarlar böylece küçük boyda da yumuşak.
    let inside = |distance: f32| (0.5 - distance).clamp(0.0, 1.0);
    let mut rgba = Vec::with_capacity((size * size) as usize * 4);
    for i in 0..(size * size) as u32 {
        let [x, y] = [i % size as u32, i / size as u32].map(|at| at as f32 + 0.5);
        let bar = BARS.iter().map(|(middle, half)| {
            let wide = inside((x - middle * size).abs() - 0.047 * size);
            wide * inside((y - size / 2.0).abs() - half * size)
        });
        let bar = bar.fold(0.0, f32::max);
        let [r, g, b, _] = theme::ACCENTS[0].1.to_array();
        let mix = |color: u8| (f32::from(color) + (255.0 - f32::from(color)) * bar) as u8;
        let edge = inside((x - size / 2.0).hypot(y - size / 2.0) - size / 2.0 + 0.5);
        rgba.extend_from_slice(&[mix(r), mix(g), mix(b), (edge * 255.0) as u8]);
    }
    rgba
}
