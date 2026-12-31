//! Eksik programları gerekince kurmak; şarkılar yavaş açılmaya ya da açılmamaya başlayınca bunu
//! fark edip güncellemeyi önermek.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{Account, Address, App, Msg, Phase};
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
    /// Bu bilgisayarda olmayanlar; kurulunca boşalır.
    pub(crate) missing: Vec<Tool>,
    /// Şarkılarda sorun görüldü; bildirim ekranda dursun.
    pub(crate) notice: bool,
    slow: u32,
    looked: Option<Instant>,
}

impl App {
    /// Açılışta eksiklere bakıldı. Girişsiz dinleyen onlarca megabayt inmesini beklemesin.
    pub(super) fn receive_missing(&mut self, missing: Vec<Tool>) {
        self.mending.missing = missing;
        if self.account == Account::SignedIn {
            self.prepare_solver();
        } else {
            self.prepare_waiting();
        }
    }

    /// Girişli hızlı yolun gerektirdiklerini hazırlar.
    pub(super) fn prepare_solver(&mut self) {
        if matches!(self.mending.state, Repair::Working(_)) || solver::ready().is_some() {
            return;
        }
        if !self.mending.missing.is_empty() {
            return self.set_up(self.mending.missing.clone());
        }
        let agent = self.client.agent.clone();
        self.outbox.run(move || {
            solver::prepare(&agent);
            Msg::SolverReady
        });
    }

    /// Şarkı bu hatayla açılmadı; eksik programlar kurulunca açılabilir mi?
    pub(super) fn needs_tools(&self, error: &str) -> bool {
        let untried = matches!(self.mending.state, Repair::Idle);
        untried && !self.mending.missing.is_empty() && !is_robot_check(error)
    }

    pub(super) fn set_up(&mut self, missing: Vec<Tool>) {
        let progress = Arc::new(Progress::default());
        self.mending.state = Repair::Working(progress.clone());
        self.mending.missing.clone_from(&missing);
        self.mending.notice = true;
        let (agent, ctx) = (self.client.agent.clone(), self.outbox.ctx.clone());
        self.outbox.run(move || {
            let songs_wait = repair::SETTING_UP.lock().unwrap_or_else(|e| e.into_inner());
            let find = |&tool| Ok((tool, repair::latest(&agent, tool)?));
            let releases = missing.iter().map(find).collect::<Result<Vec<_>, String>>();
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
                if self.account == Account::SignedIn {
                    // Beklerken girişsiz bulunanlar 128 kbps; sıradakiler yeniden bulunsun.
                    let guest = |address: &Address| matches!(address, Address::Ready(i) if i.source == Source::Guest);
                    self.addresses.retain(|_, address| !guest(address));
                    self.prepare_next();
                }
                self.try_again();
            }
            Err(e) => {
                if self.is_stuck() {
                    self.phase = Phase::Failed(e.clone());
                }
                self.mending.state = Repair::Failed(e);
                self.mending.notice = true;
            }
        }
    }

    /// Çalınmak istenen şarkının adresi yok, arayan da yok: kurulumu bekliyor.
    fn is_stuck(&self) -> bool {
        let track = self.current_track().filter(|_| self.phase == Phase::Loading);
        track.is_some_and(|track| !self.addresses.contains_key(&track.id))
    }

    /// Açılamayan şarkı baştan denensin.
    fn try_again(&mut self) {
        if self.is_stuck() {
            self.load_current();
        } else if matches!(self.phase, Phase::Failed(_)) {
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
            let repaint = || ctx.request_repaint();
            let outcome = repair::install(&agent, &data, Tool::YtDlp, &release, &progress, repaint);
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
