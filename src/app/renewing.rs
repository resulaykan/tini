//! Tını'nın yeni sürümünü arkada kurmak ve yeniden başlatmayı önermek.

use std::sync::Arc;
use std::time::Duration;

use super::{App, Msg, Outbox};
use crate::repair::{Progress, Release};
use crate::shell::Wish;
use crate::update;

/// Açılış ve ilk şarkı bununla yarışmasın.
const FIRST_LOOK: Duration = Duration::from_secs(20);
const LOOK_AGAIN: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Default)]
pub(crate) enum Renewal {
    #[default]
    Idle,
    Looking,
    /// Eldeki en yenisi.
    Current,
    Working(Arc<Progress>),
    /// Yerine kondu; yeniden başlatınca bu sürüm açılacak.
    Ready(String),
    Failed(String),
}

#[derive(Default)]
pub(crate) struct Renewing {
    pub(crate) state: Renewal,
    /// "Yeniden başlat" önerisi ekranda dursun.
    pub(crate) notice: bool,
    /// İndirilen dosya kendini yeni kurdu, haberi ekranda dursun.
    pub(crate) installed: bool,
}

/// Uygulama açık kaldıkça arada bir yeni sürüme bakılmasını ister.
pub(super) fn keep_looking(outbox: Outbox) {
    if cfg!(test) {
        return;
    }
    std::thread::spawn(move || {
        update::tidy();
        std::thread::sleep(FIRST_LOOK);
        loop {
            outbox.send(Msg::LookForVersion);
            std::thread::sleep(LOOK_AGAIN);
        }
    });
}

impl App {
    pub fn welcome(&mut self, installed: bool) {
        self.renewing.installed = installed;
    }

    /// `asked`: kullanıcı düğmeye bastı; o zaman olmazsa sebebi yazılır.
    pub(super) fn look_for_version(&mut self, asked: bool) {
        if matches!(self.renewing.state, Renewal::Looking | Renewal::Working(_) | Renewal::Ready(_)) {
            return;
        }
        self.renewing.state = Renewal::Looking;
        let agent = self.client.agent.clone();
        self.outbox.run(move || Msg::Version(asked, update::look(&agent)));
    }

    pub(super) fn receive_version(&mut self, asked: bool, found: Result<Option<Release>, String>) {
        let release = match found {
            Ok(Some(release)) => release,
            Ok(None) => return self.renewing.state = Renewal::Current,
            Err(e) if asked => return self.renewing.state = Renewal::Failed(e),
            Err(_) => return self.renewing.state = Renewal::Idle,
        };
        let progress = Arc::new(Progress::default());
        self.renewing.state = Renewal::Working(progress.clone());
        let (agent, ctx) = (self.client.agent.clone(), self.outbox.ctx.clone());
        self.outbox.run(move || {
            let exe = std::env::current_exe().map_err(|e| e.to_string());
            let outcome = exe.and_then(|exe| {
                update::install(&agent, &exe, &release, &progress, || ctx.request_repaint())
            });
            Msg::Renewed(outcome.map(|()| release.version))
        });
    }

    pub(super) fn receive_renewal(&mut self, outcome: Result<String, String>) {
        self.renewing.notice = outcome.is_ok();
        self.renewing.state = match outcome {
            Ok(version) => Renewal::Ready(version),
            Err(e) => Renewal::Failed(e), // yalnızca ayarlarda görünür
        };
    }

    /// Ayarlardaki düğme: hazırsa yeniden başlatır, değilse yeni sürüm arar.
    pub(super) fn renew(&mut self) {
        if !matches!(self.renewing.state, Renewal::Ready(_)) {
            return self.look_for_version(true);
        }
        match update::restart() {
            Ok(()) => self.wish = Some(Wish::Quit),
            Err(e) => self.say(&e),
        }
    }
}
