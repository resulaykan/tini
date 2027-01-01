//! Kapanan sayfalar: az önce bakılan bir yere dönülünce internet beklenmesin.

use std::time::{Duration, Instant};

use super::{Alive, App, Body, Page, Section};
use crate::api::{LIKED, Track};
use crate::feed::Link;

/// Bundan eskisi yeniden yüklenir; ana sayfa, keşfet gibi yerler gün içinde değişiyor.
const FRESH: Duration = Duration::from_secs(5 * 60);
const COUNT: usize = 8;
/// Bundan uzun liste bellekte boşuna yer tutmasın.
const LONGEST: usize = 500;

/// Hesapta yapılan değişikliğin sayfalara yansıması; bu arada yüklenen sayfa saklanmaz.
const SETTLING: Duration = Duration::from_secs(5);

/// Yüklendiği an ve içeriği.
type Seen = (Instant, Body);

/// Kapanan sayfaların içeriği, yeniden eskiye.
#[derive(Default)]
pub(super) struct Kept {
    pages: Vec<Seen>,
    /// Bundan önce yüklenen sayfalar eskimiş sayılır.
    since: Option<Instant>,
}

impl Kept {
    /// Kapanan sayfayı saklar. Yarım kalmış, hatalı ya da kendiliğinden değişen sayfa saklanmaz.
    fn put(&mut self, page: Page) {
        if self.is_worth(&page) {
            self.pages.insert(0, (page.loaded, page.body));
            self.pages.truncate(COUNT);
        }
    }

    fn is_worth(&self, page: &Page) -> bool {
        let whole = !page.loading && page.error.is_none();
        let current = self.since.is_none_or(|since| page.loaded > since);
        whole && current && page.loaded.elapsed() < FRESH && match &page.body {
            Body::Feed { link, feed, chip } => {
                let changes = link.id == Section::History.id();
                !changes && chip.is_none() && !feed.shelves.is_empty()
            }
            Body::List { list, tracks, .. } => {
                list.id != LIKED && (1..=LONGEST).contains(&tracks.len())
            }
            Body::Search { .. } | Body::Stats(_) => false,
        }
    }

    fn take(&mut self, wanted: impl Fn(&Body) -> bool) -> Option<Seen> {
        self.pages.retain(|(loaded, _)| loaded.elapsed() < FRESH);
        let at = self.pages.iter().position(|(_, body)| wanted(body))?;
        Some(self.pages.remove(at))
    }

    /// Hesapta bir şey değişti; saklananlar eskimiş olabilir.
    pub fn clear(&mut self) {
        self.pages.clear();
        self.since = Some(Instant::now() + SETTLING);
    }

    pub fn each_track(&mut self, change: &mut impl FnMut(&mut Track)) {
        self.pages.iter_mut().for_each(|(_, body)| body.each_track(change));
    }
}

impl Body {
    pub(super) fn each_track(&mut self, change: &mut impl FnMut(&mut Track)) {
        match self {
            Self::Feed { feed, .. } | Self::Search { feed, .. } => feed.each_track(change),
            Self::List { tracks, .. } => tracks.iter_mut().for_each(change),
            Self::Stats(_) => {}
        }
    }

    fn copy(&self) -> Option<Self> {
        match self {
            Self::Feed { link, feed, chip } => {
                Some(Self::Feed { link: link.clone(), feed: feed.clone(), chip: *chip })
            }
            Self::List { list, details, tracks, .. } => Some(Self::List {
                list: list.clone(),
                details: details.clone(),
                tracks: tracks.clone(),
                alive: Alive::default(),
            }),
            Self::Search { .. } | Self::Stats(_) => None,
        }
    }

    pub(super) fn is_feed(&self, wanted: &Link) -> bool {
        matches!(self, Self::Feed { link, .. } if link == wanted)
    }

    pub(super) fn is_list(&self, id: &str) -> bool {
        matches!(self, Self::List { list, .. } if list.id == id)
    }
}

impl App {
    /// İlk sayfa (ana sayfa) dışındakileri kapatır.
    pub(super) fn close_pages(&mut self) {
        for page in self.pages.drain(1.min(self.pages.len())..) {
            self.kept.put(page);
        }
    }

    /// Üstteki sayfayı kapatır.
    pub(super) fn close_page(&mut self) {
        if let Some(page) = self.pages.pop() {
            self.kept.put(page);
        }
    }

    /// Bu sayfaya az önce bakıldıysa beklemeden yeniden açar. İçeriği kapananlardan ya da geri
    /// tuşuyla dönülecek olanlardan gelir.
    pub(super) fn open_again(&mut self, wanted: impl Fn(&Body) -> bool) -> bool {
        let Self { pages, kept, .. } = self;
        let seen = kept.take(&wanted).or_else(|| {
            let page = pages.iter().rev().find(|page| wanted(&page.body) && kept.is_worth(page))?;
            Some((page.loaded, page.body.copy()?))
        });
        let Some((loaded, body)) = seen else { return false };
        let number = self.new_number();
        self.push(number, body);
        if let Some(page) = self.pages.last_mut() {
            (page.loading, page.loaded) = (false, loaded);
        }
        true
    }

    /// Üstteki sayfa zaten bu mu? Hata verdiyse yeniden denensin diye sayılmaz.
    pub(super) fn is_open(&self, wanted: impl Fn(&Body) -> bool) -> bool {
        self.pages.last().is_some_and(|page| wanted(&page.body) && page.error.is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::Playlist;
    use crate::feed::Feed;

    fn list(id: &str, songs: usize) -> Page {
        let list = Playlist { id: id.into(), ..Playlist::default() };
        let tracks = vec![Track::default(); songs];
        let body = Body::List { list, details: Default::default(), tracks, alive: Default::default() };
        Page { number: 1, loading: false, error: None, loaded: Instant::now(), body }
    }

    #[test]
    fn only_whole_pages_come_back() {
        let mut kept = Kept::default();
        kept.put(list("VLPL1", 3));
        kept.put(Page { loading: true, ..list("VLPL2", 3) });
        kept.put(Page { error: Some("olmadı".into()), ..list("VLPL3", 3) });
        kept.put(list("VLPL4", 0));
        kept.put(list(LIKED, 3));
        let empty = Body::Feed { link: Link::new("UC1"), feed: Feed::default(), chip: None };
        kept.put(Page { body: empty, ..list("", 0) });
        assert_eq!(kept.pages.len(), 1);
        assert!(kept.take(|body| body.is_list("VLPL2")).is_none());
        assert!(kept.take(|body| body.is_list("VLPL1")).is_some());
        assert!(kept.take(|body| body.is_list("VLPL1")).is_none(), "alınan sayfa artık açık, burada durmaz");

        for i in 0..20 {
            kept.put(list(&format!("VLPL{i}"), 3));
        }
        assert_eq!(kept.pages.len(), COUNT);
        assert!(kept.take(|body| body.is_list("VLPL19")).is_some() && kept.take(|body| body.is_list("VLPL1")).is_none());
        if let Some(old) = Instant::now().checked_sub(FRESH) {
            kept.put(Page { loaded: old, ..list("VLPLeski", 3) });
            assert!(kept.take(|body| body.is_list("VLPLeski")).is_none(), "eskisi yeniden yüklenmeli");
        }
        kept.clear();
        assert!(kept.pages.is_empty());
        kept.put(list("VLPL1", 3));
        assert!(kept.pages.is_empty(), "değişiklik sunucuya henüz yansımamış olabilir");
    }
}
