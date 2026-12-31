//! Hesapta bir şey değiştiren işler: beğeni, kitaplık, abonelik, çalma listeleri, geçmiş.
//!
//! Çoğu değişiklik önce ekranda gösterilip sonra gönderiliyor ki düğmeler anında tepki
//! versin. Sunucu kabul etmezse `Undo` ekranı eski hâline döndürüyor.

use std::time::Instant;

use super::{Account, App, Body, Dialog, Lazy, Msg, Page, Panel};
use crate::api::{
    Addition, ApiError, Choice, Client, Fields, Origin, Playlist, Privacy, Rating, Track, bare,
};

/// Gönderilemeyen değişikliğin nasıl geri alınacağı. Sayılar sayfanın ya da pencerenin numarası.
pub enum Undo {
    Rating(String, Option<Rating>),
    Saved(String, Option<bool>),
    ListSaved(u64, bool),
    Subscribed(u64, bool),
    Chosen(u64, usize, bool),
    /// Ekrandaki sıra artık doğru olmayabilir; sayfayı yeniden yükle.
    Reload(u64),
}

/// "Listeye ekle" penceresi.
pub struct AddTo {
    pub(super) number: u64,
    /// Eklenen şarkının ya da listenin adı.
    pub title: String,
    pub what: Addition,
    pub choices: Lazy<Vec<Choice>>,
}

/// Yeni liste ya da liste düzenleme formu.
pub struct ListForm {
    pub number: u64,
    /// Düzenlenen listenin kimliği ve şu anki hâli; yeni listede yok.
    editing: Option<(String, Fields)>,
    /// Yeni listenin ilk içeriği.
    what: Option<Addition>,
    pub fields: Fields,
    pub sending: bool,
    pub error: Option<String>,
}

impl ListForm {
    pub fn is_new(&self) -> bool {
        self.editing.is_none()
    }

    pub fn is_ready(&self) -> bool {
        !self.fields.title.trim().is_empty() && !self.sending
    }
}

impl App {
    /// Hesap isteyen işlerden önce; giriş yoksa söyler.
    pub(super) fn signed_in(&mut self) -> bool {
        let signed_in = self.account == Account::SignedIn;
        if !signed_in {
            self.say("Bunun için önce oturum aç");
        }
        signed_in
    }

    /// İsteği arkada gönderir; olmazsa `undo` uygulanır.
    fn send(&self, undo: Undo, job: impl FnOnce(&Client) -> Result<(), ApiError> + Send + 'static) {
        let (client, outbox) = (self.client.clone(), self.outbox.clone());
        std::thread::spawn(move || {
            if let Err(e) = job(&client) {
                outbox.send(Msg::Refused(undo, e));
            }
        });
    }

    pub(super) fn undo(&mut self, undo: Undo, error: ApiError) {
        let error = self.explain(error);
        self.say(&error);
        match undo {
            Undo::Rating(id, old) => self.each_copy(&id, |track| track.rating = old),
            Undo::Saved(id, old) => self.each_copy(&id, |track| track.saved = old),
            Undo::ListSaved(number, old) => {
                if let Some(Body::List { details, .. }) = self.body(number) {
                    details.saved = Some(old);
                }
            }
            Undo::Subscribed(number, old) => {
                if let Some(Body::Feed { feed, .. }) = self.body(number)
                    && let Some(channel) = feed.header.as_mut().and_then(|h| h.channel.as_mut())
                {
                    channel.subscribed = old;
                }
            }
            Undo::Chosen(number, index, old) => {
                if let Some(Dialog::AddTo(AddTo { number: open, choices: Lazy::Ready(choices), .. })) =
                    &mut self.dialog
                    && *open == number
                {
                    choices[index].contains = old;
                }
            }
            Undo::Reload(number) => {
                if self.page().number == number {
                    self.reload();
                }
            }
        }
    }

    fn body(&mut self, number: u64) -> Option<&mut Body> {
        let page = self.pages.iter_mut().find(|page| page.number == number)?;
        Some(&mut page.body)
    }

    /// Aynı şarkı sırada, açık sayfalarda ve "Benzer" sekmesinde olabilir; hepsini değiştirir.
    pub(super) fn each_copy(&mut self, id: &str, mut change: impl FnMut(&mut Track)) {
        let mut change = |track: &mut Track| {
            if track.id == id {
                change(track);
            }
        };
        self.queue.iter_mut().for_each(&mut change);
        self.listening.iter_mut().for_each(|listening| change(&mut listening.track));
        for page in &mut self.pages {
            match &mut page.body {
                Body::Feed { feed, .. } | Body::Search { feed, .. } => feed.each_track(&mut change),
                Body::List { tracks, .. } => tracks.iter_mut().for_each(&mut change),
                Body::Stats(_) => {}
            }
        }
        if let Lazy::Ready(feed) = &mut self.related {
            feed.each_track(&mut change);
        }
    }

    pub(super) fn rate(&mut self, track: &Track, rating: Rating) {
        if !self.signed_in() {
            return;
        }
        self.each_copy(&track.id, |track| track.rating = Some(rating));
        if rating == Rating::Liked {
            self.look.liked = Some((track.id.clone(), Instant::now()));
        }
        self.say(match rating {
            Rating::Liked => "Beğendiklerine eklendi",
            Rating::Disliked => "Beğenmediklerine eklendi",
            Rating::None => "Beğeni kaldırıldı",
        });
        let id = track.id.clone();
        self.send(Undo::Rating(id.clone(), track.rating), move |client| client.rate(&id, rating));
    }

    pub(super) fn save_track(&mut self, track: &Track) {
        if !self.signed_in() {
            return;
        }
        let saved = track.saved != Some(true);
        self.each_copy(&track.id, |track| track.saved = Some(saved));
        self.say(if saved { "Kitaplığına eklendi" } else { "Kitaplığından çıkarıldı" });
        let id = track.id.clone();
        self.send(Undo::Saved(id.clone(), track.saved), move |client| client.save_track(&id, saved));
    }

    /// Açık albümü ya da listeyi kitaplığa ekler, ekliyse çıkarır.
    pub(super) fn save_list(&mut self) {
        if !self.signed_in() {
            return;
        }
        let Some(Page { number, body: Body::List { list, details, .. }, .. }) = self.pages.last_mut()
        else {
            return;
        };
        let (Some(id), Some(old)) = (details.playlist.clone(), details.saved) else { return };
        details.saved = Some(!old);
        let number = *number;
        if !list.is_album() {
            // Soldaki listeler de hemen uysun.
            if old {
                self.playlists.retain(|other| other.id != list.id);
            } else {
                self.playlists.insert(1.min(self.playlists.len()), list.clone());
            }
        }
        self.say(if old { "Kitaplığından çıkarıldı" } else { "Kitaplığına eklendi" });
        self.send(Undo::ListSaved(number, old), move |client| client.save_list(&id, !old));
    }

    pub(super) fn subscribe(&mut self) {
        if !self.signed_in() {
            return;
        }
        let Some(page) = self.pages.last_mut() else { return };
        let Body::Feed { feed, .. } = &mut page.body else { return };
        let Some(channel) = feed.header.as_mut().and_then(|h| h.channel.as_mut()) else { return };
        let (id, old, number) = (channel.id.clone(), channel.subscribed, page.number);
        channel.subscribed = !old;
        self.say(if old { "Abonelikten çıktın" } else { "Abone oldun" });
        self.send(Undo::Subscribed(number, old), move |client| client.subscribe(&id, !old));
    }

    // --- Çalma listeleri --------------------------------------------------------------

    pub(super) fn open_add_to(&mut self, title: String, what: Addition) {
        if !self.signed_in() {
            return;
        }
        let number = self.new_number();
        let (client, asked) = (self.client.clone(), what.clone());
        self.outbox.run(move || Msg::Choices(number, client.choices(&asked)));
        self.dialog = Some(Dialog::AddTo(AddTo { number, title, what, choices: Lazy::Loading }));
    }

    pub(super) fn receive_choices(&mut self, number: u64, outcome: Result<Vec<Choice>, ApiError>) {
        let outcome = outcome.map_err(|e| self.explain(e));
        let Some(Dialog::AddTo(dialog)) = &mut self.dialog else { return };
        if dialog.number == number {
            dialog.choices = match outcome {
                Ok(choices) => Lazy::Ready(choices),
                Err(e) => Lazy::Missing(e),
            };
        }
    }

    /// Penceredeki listeye ekler; şarkı zaten oradaysa çıkarır.
    pub(super) fn choose(&mut self, index: usize) {
        let Some(Dialog::AddTo(dialog)) = &mut self.dialog else { return };
        let Lazy::Ready(choices) = &mut dialog.choices else { return };
        let Some(choice) = choices.get_mut(index) else { return };
        let remove = choice.remove.clone().filter(|_| choice.contains);
        let adding = remove.is_none();
        let old = std::mem::replace(&mut choice.contains, adding);
        let body = remove.unwrap_or_else(|| choice.add.clone());
        let (title, list, number) = (choice.list.title.clone(), choice.list.id.clone(), dialog.number);
        self.say(&if adding {
            format!("“{title}” listesine eklendi")
        } else {
            format!("“{title}” listesinden çıkarıldı")
        });
        let outbox = self.outbox.clone();
        self.send(Undo::Chosen(number, index, old), move |client| {
            client.edit(body)?;
            outbox.send(Msg::ListChanged(list));
            Ok(())
        });
    }

    /// Bir liste arkada değişti; şu an açıksa yeniden yükle.
    pub(super) fn list_changed(&mut self, id: &str) {
        if matches!(&self.page().body, Body::List { list, .. } if list.id == id) {
            self.reload();
        }
    }

    pub(super) fn new_list(&mut self, what: Option<Addition>) {
        if !self.signed_in() {
            return;
        }
        let fields =
            Fields { title: String::new(), about: String::new(), privacy: Privacy::Private };
        self.open_form(None, what, fields);
    }

    pub(super) fn edit_list(&mut self) {
        let Body::List { list, details, .. } = &self.page().body else { return };
        let Some(own) = details.own.clone() else { return };
        self.open_form(Some((list.id.clone(), own.clone())), None, own);
    }

    fn open_form(
        &mut self,
        editing: Option<(String, Fields)>,
        what: Option<Addition>,
        fields: Fields,
    ) {
        let number = self.new_number();
        let form = ListForm { number, editing, what, fields, sending: false, error: None };
        self.dialog = Some(Dialog::List(form));
    }

    pub(super) fn submit_form(&mut self) {
        let Some(Dialog::List(form)) = &mut self.dialog else { return };
        if !form.is_ready() {
            return;
        }
        form.fields.title = form.fields.title.trim().to_owned();
        (form.sending, form.error) = (true, None);
        let (number, fields) = (form.number, form.fields.clone());
        let (editing, what) = (form.editing.clone(), form.what.clone());
        let client = self.client.clone();
        self.outbox.run(move || {
            let outcome = match &editing {
                Some((id, old)) => client.change_list(id, old, &fields).map(|()| id.clone()),
                None => client.create_list(&fields, what.as_ref()),
            };
            Msg::FormSent(number, fields, outcome)
        });
    }

    pub(super) fn receive_form(
        &mut self,
        number: u64,
        fields: Fields,
        outcome: Result<String, ApiError>,
    ) {
        let outcome = outcome.map_err(|e| self.explain(e));
        let open = matches!(&self.dialog, Some(Dialog::List(form)) if form.number == number);
        match outcome {
            Ok(id) => {
                if open {
                    self.dialog = None;
                }
                // Kitaplığa yansıması birkaç saniye sürüyor; beklemeden biz gösterelim.
                match self.playlists.iter_mut().find(|list| list.id == id) {
                    Some(list) => list.title.clone_from(&fields.title),
                    None => {
                        let subtitle = "Yeni oynatma listesi".to_owned();
                        let list = Playlist { id, title: fields.title.clone(), subtitle, thumb: None };
                        self.playlists.insert(1.min(self.playlists.len()), list.clone());
                        return self.say(&format!("“{}” oluşturuldu", list.title));
                    }
                }
                self.list_changed(&id);
                self.say("Liste güncellendi");
            }
            Err(e) => match &mut self.dialog {
                Some(Dialog::List(form)) if open => {
                    (form.sending, form.error) = (false, Some(e));
                }
                _ => self.say(&e),
            },
        }
    }

    /// Silmeden önce sorar.
    pub(super) fn ask_delete(&mut self) {
        if let Body::List { list, .. } = &self.page().body {
            self.dialog = Some(Dialog::DeleteList(list.clone()));
        }
    }

    pub(super) fn delete_list(&mut self) {
        let Some(Dialog::DeleteList(list)) = self.dialog.take() else { return };
        let client = self.client.clone();
        self.outbox.run(move || {
            let outcome = client.delete_list(&list.id);
            Msg::ListDeleted(list, outcome)
        });
    }

    pub(super) fn list_deleted(&mut self, list: &Playlist, outcome: Result<(), ApiError>) {
        if let Err(e) = outcome {
            let error = self.explain(e);
            return self.say(&error);
        }
        self.playlists.retain(|other| other.id != list.id);
        self.pages.retain(|page| !matches!(&page.body, Body::List { list: open, .. } if open.id == list.id));
        self.say(&format!("“{}” silindi", list.title));
    }

    /// Açık listeden (bizimse) bir satırı çıkarır.
    pub(super) fn remove_from_page(&mut self, index: usize) {
        let Some(page) = self.pages.last_mut() else { return };
        let Body::List { list, tracks, .. } = &mut page.body else { return };
        let Some(Origin::List(place)) = tracks.get(index).and_then(|track| track.origin.clone())
        else {
            return;
        };
        let (track, list, number) = (tracks.remove(index), list.id.clone(), page.number);
        self.say("Listeden kaldırıldı");
        self.send(Undo::Reload(number), move |client| {
            client.remove_from_list(&list, &place, &track.id)
        });
    }

    /// Açık listede bir şarkıyı `to` yerindekinin önüne taşır.
    pub(super) fn move_in_page(&mut self, from: usize, to: usize) {
        let Some(page) = self.pages.last_mut() else { return };
        let Body::List { list, tracks, .. } = &mut page.body else { return };
        let place = |index: usize| match &tracks.get(index)?.origin {
            Some(Origin::List(place)) => Some(place.clone()),
            _ => None,
        };
        let (Some(moved), before) = (place(from), place(to)) else { return };
        move_item(tracks, from, to);
        let (list, number) = (list.id.clone(), page.number);
        self.send(Undo::Reload(number), move |client| {
            client.move_in_list(&list, &moved, before.as_deref())
        });
    }

    // --- Geçmiş -----------------------------------------------------------------------

    /// Şarkı gerçekten dinlenmeye başladıysa hesabın geçmişine işler. Her karede çağrılır.
    pub(super) fn note_listening(&mut self) {
        let wanted = self.settings.history && self.account == Account::SignedIn;
        if !wanted || self.phase != super::Phase::Playing || self.noted == self.loaded {
            return;
        }
        let left = super::listening::LISTENED - self.player.position();
        if left > 0.0 {
            // Pencere simge durumundayken başka uyandıran yok.
            let wait = std::time::Duration::from_secs_f64(left + 0.05);
            return self.outbox.ctx.request_repaint_after(wait);
        }
        self.noted = self.loaded;
        let Some(id) = self.current_track().map(|track| track.id.clone()) else { return };
        let client = self.client.clone();
        self.outbox.run(move || Msg::Noted(client.note_play(&id)));
    }

    pub(super) fn forget_play(&mut self, track: &Track) {
        let Some(Origin::History(token)) = track.origin.clone() else { return };
        if let Some(Page { number, body: Body::Feed { feed, .. }, .. }) = self.pages.last_mut() {
            let number = *number;
            feed.remove_tracks(|other| other.origin == track.origin);
            self.say("Geçmişten kaldırıldı");
            self.send(Undo::Reload(number), move |client| client.feedback(&token));
        }
    }

    // --- Bilgi pencereleri ------------------------------------------------------------

    pub(super) fn open_credits(&mut self, track: &Track) {
        let number = self.new_number();
        let (client, id) = (self.client.clone(), track.id.clone());
        self.outbox.run(move || Msg::Credits(number, client.credits(&id)));
        let title = track.title.clone();
        self.dialog = Some(Dialog::Text { number, title, parts: Lazy::Loading });
    }

    pub(super) fn receive_credits(
        &mut self,
        number: u64,
        outcome: Result<Vec<(String, String)>, ApiError>,
    ) {
        let outcome = outcome.map_err(|e| self.explain(e));
        if let Some(Dialog::Text { number: open, parts, .. }) = &mut self.dialog
            && *open == number
        {
            *parts = match outcome {
                Ok(found) if found.is_empty() => Lazy::Missing("Bu şarkının jeneriği yok.".into()),
                Ok(found) => Lazy::Ready(found),
                Err(e) => Lazy::Missing(e),
            };
        }
    }

    pub(super) fn open_settings(&mut self, panel: Option<Panel>) {
        self.dialog = panel.map(Dialog::Settings);
    }
}

/// `from` sırasındakini, `to` sırasındakinin önüne alır.
pub(super) fn move_item<T>(items: &mut [T], from: usize, to: usize) {
    if from < to {
        items[from..to].rotate_left(1);
    } else {
        items[to..=from].rotate_right(1);
    }
}

/// Paylaşılabilecek adresler.
pub mod address {
    use super::*;

    pub fn of_track(track: &Track) -> String {
        format!("https://music.youtube.com/watch?v={}", track.id)
    }

    /// `playlist`: listenin asıl kimliği (`Details::playlist`).
    pub fn of_list(list: &Playlist, playlist: Option<&str>) -> String {
        match playlist {
            Some(id) => format!("https://music.youtube.com/playlist?list={id}"),
            None if list.is_album() || list.id.starts_with("MPSP") => {
                format!("https://music.youtube.com/browse/{}", list.id)
            }
            None => format!("https://music.youtube.com/playlist?list={}", bare(&list.id)),
        }
    }

    pub fn of_artist(id: &str) -> String {
        format!("https://music.youtube.com/channel/{id}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_items() {
        let moved = |from, to| {
            let mut items = ['a', 'b', 'c', 'd'];
            move_item(&mut items, from, to);
            items.iter().collect::<String>()
        };
        assert_eq!(moved(0, 4), "bcda");
        assert_eq!(moved(0, 2), "bacd");
        assert_eq!(moved(3, 0), "dabc");
        assert_eq!(moved(2, 2), "abcd");
        assert_eq!(moved(1, 2), "abcd", "kendi altına bırakmak bir şey değiştirmez");
    }

    #[test]
    fn share_addresses() {
        let list = |id: &str| Playlist { id: id.into(), ..Playlist::default() };
        let site = "https://music.youtube.com/";
        assert_eq!(address::of_list(&list("VLPL1"), None), format!("{site}playlist?list=PL1"));
        assert_eq!(address::of_list(&list("MPREb_1"), None), format!("{site}browse/MPREb_1"));
        let album = address::of_list(&list("MPREb_1"), Some("OLAK1"));
        assert_eq!(album, format!("{site}playlist?list=OLAK1"));
    }
}
