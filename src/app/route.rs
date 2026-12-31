//! Şarkının adresini aramaya hangi yoldan başlanacağı.
//!
//! Girişli yollar yalnızca Premium hesapta işe yarıyor; öbürlerinde her şarkıda önce onları
//! denemek birkaç saniyeyi boşa harcardı.

use std::time::{Duration, Instant};

use crate::resolver::{Source, StreamInfo, is_robot_check};

/// YouTube girişsiz istekleri geri çevirmeye başlayınca, kullanıcı istemeden bu kadar
/// süre yeni istek atılmaz. Üstelemek engeli uzatır.
const REST: Duration = Duration::from_secs(10 * 60);
/// Kendi girişsiz isteğimizin adresleri bu kadar kez açılmazsa hep yt-dlp'ye sorulur.
const PATIENCE: u32 = 2;

#[derive(Default)]
pub(super) struct Route {
    /// Girişsiz adresimiz kaç kez açılmadı?
    refusals: u32,
    resting: Option<Instant>,
}

impl Route {
    /// `premium`: `None` ise bilinmiyor.
    pub(super) fn start(&self, from: Source, premium: Option<bool>) -> Source {
        match premium {
            Some(false) if self.refusals >= PATIENCE => Source::Anonymous,
            Some(false) => from.max(Source::Guest),
            _ => from,
        }
    }

    /// Girişsiz isteğimiz işe yaramıyormuş gibi.
    #[cfg(test)]
    pub(super) fn without_guest() -> Self {
        Self { refusals: PATIENCE, resting: None }
    }

    /// `source` yolundan gelen adres çalışmadı; sırada ne var?
    /// `refused`: ağ hatası değil, YouTube vermedi.
    pub(super) fn next(&mut self, source: Source, refused: bool, premium: Option<bool>) -> Option<Source> {
        self.refusals += u32::from(refused && source == Source::Guest);
        source.next().map(|next| self.start(next, premium))
    }

    pub(super) fn heard(&mut self, outcome: &Result<StreamInfo, String>) {
        match outcome {
            Ok(_) => self.resting = None,
            Err(e) if is_robot_check(e) => self.resting = Some(Instant::now()),
            Err(_) => {}
        }
    }

    /// Kullanıcı daha tıklamadan şarkı hazırlanabilir mi?
    pub(super) fn may_guess(&self) -> bool {
        self.resting.is_none_or(|since| since.elapsed() > REST)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_premium_the_locked_routes_are_skipped() {
        let free = Some(false);
        let mut route = Route::default();
        assert_eq!(route.start(Source::Direct, free), Source::Guest);
        assert_eq!(route.next(Source::Direct, true, free), Some(Source::Guest));
        assert_eq!(route.next(Source::Guest, true, free), Some(Source::Anonymous));
        assert_eq!(route.start(Source::Direct, free), Source::Guest); // bir kez olabilir
        assert_eq!(route.next(Source::Guest, true, free), Some(Source::Anonymous));
        assert_eq!(route.start(Source::Direct, free), Source::Anonymous);
        assert_eq!(route.next(Source::Anonymous, true, free), None);
    }

    #[test]
    fn premium_goes_one_step_at_a_time() {
        for premium in [Some(true), None] {
            let mut route = Route::default();
            for _ in 0..3 {
                assert_eq!(route.next(Source::Direct, true, premium), Some(Source::SignedIn));
                assert_eq!(route.next(Source::SignedIn, true, premium), Some(Source::Guest));
                assert_eq!(route.next(Source::Guest, true, premium), Some(Source::Anonymous));
            }
            assert_eq!(route.start(Source::Direct, premium), Source::Direct);
        }
    }

    #[test]
    fn stops_guessing_after_a_robot_check() {
        let mut route = Route::default();
        route.heard(&Err("Bu video bulunduğun ülkede açılmıyor".into()));
        assert!(route.may_guess());
        route.heard(&Err("[youtube] x: Sign in to confirm you're not a bot. Use --cookies".into()));
        assert!(!route.may_guess());
    }
}
