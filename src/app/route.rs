//! Şarkının adresini aramaya hangi yoldan başlanacağı.
//!
//! Hızlı yolun adresleri Premium olmayan hesaba açılmayabiliyor. Bunu bir kez gördükten
//! sonra her şarkıda yeniden denemek birkaç saniyeyi boşa harcıyor.

use std::time::{Duration, Instant};

use crate::resolver::{Source, StreamInfo, is_robot_check};

/// YouTube girişsiz istekleri geri çevirmeye başlayınca, kullanıcı istemeden bu kadar
/// süre yeni istek atılmaz. Üstelemek engeli uzatır.
const REST: Duration = Duration::from_secs(10 * 60);

#[derive(Default)]
pub(super) struct Route {
    /// Bundan öncekiler bu hesapta işe yaramıyor.
    first: Option<Source>,
    resting: Option<Instant>,
}

impl Route {
    pub(super) fn start(&self, from: Source) -> Source {
        self.first.filter(|&first| first > from).unwrap_or(from)
    }

    /// `source` yolundan gelen adres çalışmadı; sırada ne var?
    /// `refused`: ağ hatası değil, YouTube vermedi. `premium`: `None` ise bilinmiyor.
    pub(super) fn next(&mut self, source: Source, refused: bool, premium: Option<bool>) -> Option<Source> {
        if refused && premium == Some(false) && source < Source::Anonymous {
            // yt-dlp'nin girişli yolu da aynı kapıyı çalıyor, onu da atla.
            self.first = Some(Source::Anonymous);
            return self.first;
        }
        source.next()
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
    fn a_free_account_skips_the_locked_routes() {
        let mut route = Route::default();
        assert_eq!(route.start(Source::Direct), Source::Direct);
        assert_eq!(route.next(Source::Direct, true, Some(false)), Some(Source::Anonymous));
        assert_eq!(route.start(Source::Direct), Source::Anonymous);
        assert_eq!(route.next(Source::Anonymous, true, Some(false)), None);
    }

    #[test]
    fn premium_and_network_trouble_go_one_step_at_a_time() {
        for (refused, premium) in [(true, Some(true)), (true, None), (false, Some(false))] {
            let mut route = Route::default();
            assert_eq!(route.next(Source::Direct, refused, premium), Some(Source::SignedIn));
            assert_eq!(route.start(Source::Direct), Source::Direct);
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
