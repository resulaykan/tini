//! Müzikle uyanma: alarmı kurmak, vakti gelince çalmak, ertelemek.

use std::time::{Duration, Instant};

use super::{Action, App, Dialog, Panel, Phase};
use crate::alarm::{self, Alarm, Wake};
use crate::settings::Settings;
use crate::shell::Wish;
use crate::stats::{self, DAY, WEEKDAYS};

/// Bu kadar saniye gecikmiş alarm (bilgisayar uyuyordu, Tını kapalıydı) artık çalmaz.
const TOO_LATE: i64 = 10 * 60;
/// Ses bu kadar sürede sonuna kadar açılır.
const RISE: f32 = 60.0;
/// Müzik bu sürede başlamazsa Windows'un alarm sesi çalar…
const PATIENCE: Duration = Duration::from_secs(25);
/// …ve kimse dokunmazsa en çok bu kadar sürer.
const BACKUP: Duration = Duration::from_secs(5 * 60);
/// Alarma bu kadar kala bilgisayarın kendiliğinden uyuması engellenir.
const VIGIL: i64 = 12 * 3600;
const SNOOZE: i64 = 10 * 60;

#[derive(Default)]
pub(super) struct Waking {
    /// Çalmaya başladığı an; ses hâlâ açılıyor.
    rising: Option<Instant>,
    /// Müziğin başlaması bekleniyor.
    waiting: Option<Instant>,
    /// Yedek ses çalıyor.
    backup: Option<Instant>,
    snoozed: Option<i64>,
    awake: bool,
}

impl App {
    /// Alarm ayarı değişti: çalacağı anı hesapla, saatin yanındaki simgeyi de ona göre göster.
    pub(super) fn arm(&mut self) {
        let now = stats::now();
        let alarm = &mut self.settings.alarm;
        if alarm.on {
            alarm.at = alarm.next(now);
        } else {
            self.waking.snoozed = None;
        }
    }

    /// Pencere kapansa da çalışmaya devam edilsin mi?
    pub(super) fn wants_tray(&self) -> bool {
        self.settings.tray || self.settings.alarm.on
    }

    /// Alarm hangi an çalacak?
    fn due(&self) -> Option<i64> {
        let alarm = self.settings.alarm.on.then_some(self.settings.alarm.at);
        alarm.into_iter().chain(self.waking.snoozed).min()
    }

    /// "Yarın 07:30'da" gibi.
    pub(crate) fn alarm_text(&self) -> Option<String> {
        let (at, now) = (self.due()?, stats::now());
        let (day, today) = (at.div_euclid(DAY), now.div_euclid(DAY));
        let minute = at.rem_euclid(DAY) / 60;
        let name = match day - today {
            0 => "Bugün".to_owned(),
            1 => "Yarın".to_owned(),
            _ => WEEKDAYS[alarm::weekday(day)].to_owned(),
        };
        let left = crate::ui::duration((at - now).max(60) as u64);
        Some(format!("{name} {:02}:{:02}, {left} sonra", minute / 60, minute % 60))
    }

    /// Vakti gelen alarmı çalar, sesi açar. Her karede çağrılır.
    pub(super) fn wake_up(&mut self) {
        let now = stats::now();
        let due = self.due();
        let awake = due.is_some_and(|at| at - now < VIGIL);
        if awake != std::mem::replace(&mut self.waking.awake, awake) {
            alarm::keep_awake(awake);
        }
        if let Some(at) = due {
            if at <= now {
                self.ring(at, now);
            } else {
                // Saat değiştirilebilir, bilgisayar uyuyup uyanabilir; dakikada bir yeniden bak.
                let wait = Duration::from_secs((at - now).clamp(1, 60) as u64);
                self.outbox.ctx.request_repaint_after(wait);
            }
        }
        self.rise();
    }

    fn ring(&mut self, at: i64, now: i64) {
        let snoozed = self.waking.snoozed.take_if(|snoozed| *snoozed == at).is_some();
        if !snoozed {
            if self.settings.alarm.repeats() {
                self.settings.alarm.at = self.settings.alarm.next(now);
            } else {
                self.settings.alarm.on = false;
            }
            self.changed = true;
            self.follow_tray();
        }
        if now - at > TOO_LATE {
            return self.say("Alarmın vakti sen yokken geçmiş; çalmadı");
        }
        self.sleep = None;
        self.wish = Some(Wish::Show);
        self.dialog = Some(Dialog::Wake { clock: clock(at) });
        if self.phase == Phase::Playing {
            return self.player.set_dim(1.0); // zaten uyanık, müziği kesme
        }
        self.apply(Action::Volume(self.settings.alarm.volume));
        self.player.set_dim(0.0);
        self.waking.rising = Some(Instant::now());
        self.waking.waiting = Some(Instant::now());
        match self.settings.alarm.wake.clone() {
            _ if snoozed && self.phase == Phase::Paused => self.toggle(),
            Wake::Song(track) => {
                self.queue_from = None;
                self.start_queue(vec![track], 0, false);
                self.extend_queue(true); // tek şarkıyla bitip susmasın
            }
            Wake::List(list) => self.apply(Action::PlayList { list, shuffle: true }),
            Wake::Queue if !self.queue.is_empty() => self.toggle(),
            Wake::Queue => {
                self.waking.waiting = Some(Instant::now() - PATIENCE); // çalacak bir şey yok
            }
        }
    }

    /// Alarm çaldıktan sonra: ses açılır, müzik gelmezse yedek ses devreye girer.
    fn rise(&mut self) {
        let playing = self.phase == Phase::Playing;
        if self.waking.waiting.is_some() || self.waking.backup.is_some() {
            if playing {
                if self.waking.waiting.is_some() {
                    self.waking.rising = Some(Instant::now());
                }
                self.quiet_backup();
            } else if self.waking.waiting.is_some_and(|since| since.elapsed() >= PATIENCE) {
                self.waking.waiting = None;
                if alarm::ring_backup(true) {
                    self.waking.backup = Some(Instant::now());
                }
            } else if self.waking.backup.is_some_and(|since| since.elapsed() >= BACKUP) {
                self.quiet_backup();
            }
            self.outbox.ctx.request_repaint_after(Duration::from_millis(500));
            if self.waking.waiting.is_some() {
                return; // ses kısık beklesin
            }
        }
        let Some(since) = self.waking.rising else { return };
        let share = since.elapsed().as_secs_f32() / RISE;
        if share >= 1.0 || self.phase == Phase::Paused {
            self.waking.rising = None;
            return self.player.set_dim(1.0);
        }
        // Kulak sesi doğrusal duymaz; kare alınca düzgün açılıyor gibi geliyor.
        self.player.set_dim((share * share).max(0.002));
        self.outbox.ctx.request_repaint_after(Duration::from_millis(100));
    }

    fn quiet_backup(&mut self) {
        self.waking.waiting = None;
        if self.waking.backup.take().is_some() {
            alarm::ring_backup(false);
        }
    }

    /// "Müziği durdur" ya da "10 dk ertele".
    pub(super) fn answer_alarm(&mut self, snooze: bool) {
        self.dialog = None;
        self.quiet_backup();
        match self.phase {
            Phase::Playing => self.toggle(),
            Phase::Loading => {
                self.player.stop();
                self.phase = Phase::Idle;
            }
            _ => {}
        }
        self.waking.rising = None;
        self.player.set_dim(1.0);
        if snooze {
            self.waking.snoozed = Some(stats::now() + SNOOZE);
            self.say("10 dakika sonra yeniden çalacak");
        }
    }

    /// Kullanıcı bir şeye dokundu; uyanmış, yedek ses sussun.
    pub(super) fn touched(&mut self) {
        if self.waking.backup.is_some() {
            self.quiet_backup();
        }
    }

    /// Menüden "Bununla uyan" dendi.
    pub(super) fn wake_with(&mut self, wake: Wake) {
        let alarm = Alarm { on: true, wake, ..self.settings.alarm.clone() };
        self.change_settings(Settings { alarm, ..self.settings.clone() });
        self.apply(Action::Dialog(Some(Panel::Alarm)));
    }

    pub(super) fn follow_tray(&self) {
        if let Some(tray) = &self.tray {
            tray.set_shown(self.wants_tray());
        }
    }
}

fn clock(at: i64) -> String {
    let minute = at.rem_euclid(DAY) / 60;
    format!("{:02}:{:02}", minute / 60, minute % 60)
}
