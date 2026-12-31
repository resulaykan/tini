//! İlk açılışta eksik programları kurmak; şarkılar yavaş açılmaya ya da açılmamaya başlayınca
//! bunu fark edip güncellemeyi önermek.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{Account, App, Msg, Phase};
use crate::repair::{self, Progress, Release, Tool};
use crate::resolver::{Source, StreamInfo, is_robot_check};
use crate::{session, solver};

/// Hızlı yol üst üste bu kadar şarkıda işe yaramazsa bir terslik var demektir.
const SLOW: u32 = 3;
/// Terslik sürse de yeni sürüm çıkmış mı diye bundan sık bakılmaz.
const LOOK_AGAIN: Duration = Duration::from_secs(60 * 60);

#[derive(Default)]
pub(crate) enum Repair {
    #[default]
    Idle,
    Looking,
    /// Eldeki en yenisi.
    Current,
    Found(Release),
    Working(Arc<Progress>),
    Failed(String),
}

#[derive(Default)]
pub(crate) struct Mending {
    pub(crate) state: Repair,
    /// Kurulu yt-dlp'nin sürümü; bakıldıysa.
    pub(crate) version: Option<String>,
    /// İlk kurulumda kurulacaklar; bitince boşalır.
    pub(crate) missing: Vec<Tool>,
    /// Şarkılarda sorun görüldü; bildirim ekranda dursun.
    pub(crate) notice: bool,
    slow: u32,
    looked: Option<Instant>,
}

impl App {
    /// Tını'nın tek dosya olarak gittiği bilgisayarda eksikleri kurar.
    pub(super) fn set_up(&mut self, missing: Vec<Tool>) {
        self.set_up_from(missing, repair::latest);
    }

    /// `find` paketin nereden ineceğini söyler; denemeler kendi paketini veriyor.
    pub(crate) fn set_up_from(
        &mut self,
        missing: Vec<Tool>,
        find: impl Fn(&ureq::Agent, Tool) -> Result<Release, String> + Send + 'static,
    ) {
        let progress = Arc::new(Progress::default());
        self.mending.state = Repair::Working(progress.clone());
        self.mending.missing.clone_from(&missing);
        self.mending.notice = true;
        let (agent, ctx) = (self.client.agent.clone(), self.outbox.ctx.clone());
        self.outbox.run(move || {
            let songs_wait = repair::SETTING_UP.lock().unwrap_or_else(|e| e.into_inner());
            let releases = missing.iter().map(|&tool| find(&agent, tool)).collect::<Result<Vec<_>, _>>();
            let outcome = releases.and_then(|releases| {
                let repaint = || ctx.request_repaint();
                repair::install_all(&agent, &session::data_dir(), &releases, &progress, repaint)
            });
            drop(songs_wait);
            if outcome.is_ok() {
                solver::prepare(&agent);
            }
            Msg::SetUp(outcome)
        });
    }

    pub(super) fn receive_set_up(&mut self, outcome: Result<(), String>) {
        match outcome {
            Ok(()) => {
                self.mending = Mending::default();
                self.say("Her şey hazır, iyi dinlemeler");
                self.outbox.send(Msg::SolverReady);
                self.try_again();
            }
            Err(e) => {
                self.mending.state = Repair::Failed(e);
                self.mending.notice = true;
            }
        }
    }

    /// Açılamayan şarkı baştan denensin.
    fn try_again(&mut self) {
        if matches!(self.phase, Phase::Failed(_)) {
            self.toggle();
        }
    }

    /// Her şarkının adresi nasıl bulundu, ona bakar.
    pub(super) fn watch_route(&mut self, from: Source, outcome: &Result<StreamInfo, String>) {
        let troubled = match outcome {
            Ok(info) if info.source == Source::Direct => {
                self.mending.slow = 0;
                false
            }
            Ok(_) if from == Source::Direct && self.account == Account::SignedIn => {
                self.mending.slow += 1;
                self.mending.slow >= SLOW
            }
            Ok(_) => false,
            Err(e) => !is_robot_check(e), // onun ilacı güncelleme değil
        };
        let busy = !matches!(self.mending.state, Repair::Idle | Repair::Current | Repair::Failed(_));
        let recent = self.mending.looked.is_some_and(|at| at.elapsed() < LOOK_AGAIN);
        if troubled && !busy && !recent && self.mending.missing.is_empty() {
            self.look_for_update(true);
        }
    }

    /// `trouble`: kullanıcı sormadı, şarkılarda sorun görüldü. O zaman yalnızca yenisi varsa söyle.
    pub(super) fn look_for_update(&mut self, trouble: bool) {
        if matches!(self.mending.state, Repair::Looking | Repair::Working(_)) {
            return;
        }
        self.mending.state = Repair::Looking;
        self.mending.looked = Some(Instant::now());
        let agent = self.client.agent.clone();
        self.outbox.run(move || {
            let release = repair::latest(&agent, Tool::YtDlp);
            Msg::Release { trouble, version: repair::installed(&session::data_dir()), release }
        });
    }

    pub(super) fn receive_release(
        &mut self,
        trouble: bool,
        version: Option<String>,
        release: Result<Release, String>,
    ) {
        self.mending.state = match release {
            Ok(release) if release.is_newer_than(version.as_deref()) => {
                self.mending.notice |= trouble;
                Repair::Found(release)
            }
            Ok(_) => Repair::Current,
            Err(_) if trouble => Repair::Idle, // internet yoksa zaten şarkı da açılmaz
            Err(e) => Repair::Failed(e),
        };
        self.mending.version = version;
    }

    /// "Güncelle"ye ya da yarım kalan kurulumda "Yeniden dene"ye basıldı.
    pub(super) fn update(&mut self) {
        if !self.mending.missing.is_empty() {
            let mut missing = std::mem::take(&mut self.mending.missing);
            missing.retain(|tool| tool.own(&session::data_dir()).is_none()); // biri kurulmuş olabilir
            return self.set_up(missing);
        }
        let Repair::Found(release) = std::mem::take(&mut self.mending.state) else {
            return self.look_for_update(false);
        };
        let progress = Arc::new(Progress::default());
        progress.expect(release.size);
        self.mending.state = Repair::Working(progress.clone());
        let (agent, ctx) = (self.client.agent.clone(), self.outbox.ctx.clone());
        self.outbox.run(move || {
            let data = session::data_dir();
            let outcome = repair::install(&agent, &data, &release, &progress, || ctx.request_repaint());
            if outcome.is_ok() {
                solver::renew(&agent); // çözücünün betiği de paketle geliyor
            }
            Msg::Repaired(outcome.map(|()| release.version))
        });
    }

    pub(super) fn receive_repair(&mut self, outcome: Result<String, String>) {
        match outcome {
            Ok(version) => {
                self.mending = Mending {
                    state: Repair::Current,
                    version: Some(version),
                    looked: Some(Instant::now()),
                    ..Mending::default()
                };
                self.say("Güncellendi; şarkılar yeniden hızlı açılmalı");
                self.try_again();
            }
            Err(e) => {
                self.say(&e);
                self.mending.state = Repair::Failed(e);
            }
        }
    }
}
