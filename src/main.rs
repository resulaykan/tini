// Yayın derlemesinde arkada boş bir konsol penceresi açılmasın.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// Arayüz testleri yalnızca Windows'ta çalışıyor; onların yardımcıları öbüründe boşta kalıyor.
#![cfg_attr(all(test, not(windows)), allow(dead_code))]

mod alarm;
mod api;
mod app;
mod autostart;
#[cfg(target_os = "macos")]
mod brave;
mod covers;
mod discord;
mod equalizer;
mod feed;
#[cfg(windows)]
mod flyout;
mod fonts;
mod gpu;
mod icons;
mod install;
mod limiter;
mod links;
mod login;
mod loudness;
mod lyrics;
mod mark;
mod media;
mod memory;
mod mixes;
#[cfg(target_os = "macos")]
mod pages;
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
mod stash;
mod stats;
mod stream;
#[cfg(target_os = "macos")]
mod strips;
mod tempo;
mod theme;
mod translate;
mod tray;
mod ui;
mod update;
#[cfg(target_os = "macos")]
mod video;

use std::process::ExitCode;
use std::time::Duration;

use winit::window::Icon;

#[cfg(target_os = "macos")]
#[global_allocator]
static MEMORY: pages::Pages = pages::Pages;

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
    let rest = args.collect::<Vec<_>>();
    if install::hand_over(&rest) {
        return ExitCode::SUCCESS;
    }
    let mut args = rest.into_iter().peekable();
    let installed = args.next_if_eq(install::INSTALLED).is_some();
    let quiet = args.next_if_eq(autostart::QUIET).is_some();
    if quiet && tray::is_running() {
        return ExitCode::SUCCESS; // zaten açık; Windows'un isteğiyle öne atlamasın
    }
    // `tini daft punk` doğrudan o aramayla açılır.
    let query = args.collect::<Vec<_>>().join(" ");
    if query.is_empty() && tray::wake_running() {
        return ExitCode::SUCCESS; // zaten açık, belki de saatin yanında bekliyor
    }
    match run_app(query, quiet, installed) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn run_app(query: String, quiet: bool, installed: bool) -> Result<(), String> {
    let options = shell::Options {
        title: "Tını",
        size: [1180.0, 740.0],
        min_size: [980.0, 560.0],
        icon: icon(),
        quiet,
    };
    shell::run(options, |ctx| {
        let mut app = app::App::new(ctx, query);
        app.welcome(installed);
        app
    })
}

pub fn http_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_per_read(Some(Duration::from_secs(15)))
        // Bağlantı açık kalsın; yeniden kurmak her seferinde ~0,1 sn kaybettiriyor.
        .max_idle_age(Duration::from_secs(120))
        // Kapakları indiren her thread'in bağlantısı açık kalabilsin.
        .max_idle_connections_per_host(6)
        .build()
        .into()
}

fn icon() -> Option<Icon> {
    Icon::from_rgba(mark::icon_pixels(64), 64, 64).ok()
}
