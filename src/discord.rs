//! Çalan şarkıyı Discord profilinde gösterir ("Dinliyor: …").
//!
//! İnternete biz bağlanmıyoruz: Discord uygulaması bilgisayarda `discord-ipc-0` adında bir
//! boru (named pipe) dinliyor, şarkıyı oraya yazıyoruz. Her mesajın önünde 8 bayt var:
//! türü ve uzunluğu, küçük bayt önce. Discord bizi, geliştirici sayfasında Tını adına açılmış
//! uygulamanın kimliğiyle tanıyor; o uygulamanın adı profilde görünüyor.

#[cfg(windows)]
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::api::Track;
use crate::covers;

/// Tını'nın Discord'daki kimliği. Gizli değil, şarkıyı gören herkese gidiyor.
const APP: &str = "1587662516530712618";
const PIPE: &str = r"\\.\pipe\discord-ipc-";
/// Discord kapalıysa bu arayla yeniden bakılır.
const RETRY: Duration = Duration::from_secs(15);
/// Discord 20 saniyede en çok 5 değişiklik kabul ediyor.
const GAP: Duration = Duration::from_secs(4);

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// Henüz denenmedi; ilk şarkıda bağlanılacak.
    Searching,
    Connected,
    /// Discord açık değil.
    Closed,
    Refused(String),
}

/// Profilde görünecek şey.
#[derive(Clone, Debug, PartialEq)]
pub struct Activity {
    id: String,
    title: String,
    artist: String,
    album: Option<String>,
    cover: Option<String>,
    /// Şarkının başladığı ve biteceği an; 1970'ten beri milisaniye.
    start: u64,
    end: Option<u64>,
}

impl Activity {
    /// `speed`: şarkı kaç kat hızda çalıyor? Discord'un saati gerçek saatle ilerliyor.
    pub fn new(track: &Track, position: f64, speed: f64) -> Self {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let passed = Duration::from_secs_f64(position.max(0.0) / speed);
        let start = now.saturating_sub(passed).as_millis() as u64;
        Self {
            id: track.id.clone(),
            title: track.title.clone(),
            artist: track.artist.clone(),
            album: track.album.clone(),
            cover: track.thumb.as_deref().map(|url| covers::sized(url, 256)),
            start,
            end: track.seconds.map(|seconds| start + (f64::from(seconds) * 1000.0 / speed) as u64),
        }
    }

    /// Aynı şarkı aynı yerinden mi çalıyor? Saatler arasındaki ufak oynamalar sayılmaz.
    fn is_same(&self, other: &Self) -> bool {
        self.id == other.id && self.start.abs_diff(other.start) < 2000 && self.end.is_some() == other.end.is_some()
    }

    fn to_json(&self) -> Value {
        const LISTENING: u32 = 2;
        const SHOW_DETAILS: u32 = 2; // üye listesinde uygulamanın değil şarkının adı yazsın
        let mut activity = json!({
            "type": LISTENING,
            "status_display_type": SHOW_DETAILS,
            "details": fit(&self.title),
            "timestamps": { "start": self.start },
            "buttons": [{
                "label": "YouTube Music'te aç",
                "url": format!("https://music.youtube.com/watch?v={}", self.id),
            }],
        });
        if !self.artist.is_empty() {
            activity["state"] = fit(&self.artist).into();
        }
        if let Some(end) = self.end {
            activity["timestamps"]["end"] = end.into();
        }
        if let Some(cover) = self.cover.as_ref().filter(|url| url.len() <= 256) {
            activity["assets"]["large_image"] = cover.as_str().into();
            if let Some(album) = &self.album {
                activity["assets"]["large_text"] = fit(album).into();
            }
        }
        activity
    }
}

/// Discord 2 harften kısa, 128 harften uzun yazıları kabul etmiyor.
fn fit(text: &str) -> String {
    let count = text.chars().count();
    if count > 128 {
        return text.chars().take(127).chain(['…']).collect();
    }
    // Görünmeyen harfle doldur; boşluk koysak Discord siliyor.
    text.chars().chain(std::iter::repeat_n('\u{200B}', 2usize.saturating_sub(count))).collect()
}

/// Discord'la konuşan thread'in kumandası; düşünce profil de boşalır.
pub struct Discord {
    tx: Sender<Option<Activity>>,
    sent: Option<Activity>,
}

impl Discord {
    /// `report` konuşan thread'den çağrılır.
    pub fn start(report: impl Fn(Status) + Send + 'static) -> Self {
        Self::start_on(PIPE, APP.into(), report)
    }

    fn start_on(pipe: &'static str, app: String, report: impl Fn(Status) + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || talk(pipe, &app, &rx, report));
        Self { tx, sent: None }
    }

    /// Her karede çağrılabilir; yalnızca bir şey değiştiyse gönderir.
    pub fn show(&mut self, activity: Option<Activity>) {
        let same = match (&self.sent, &activity) {
            (Some(old), Some(new)) => old.is_same(new),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.sent = activity.clone();
            let _ = self.tx.send(activity);
        }
    }
}

#[cfg(windows)]
type Pipe = File;
#[cfg(unix)]
type Pipe = UnixStream;

fn talk(pipe: &str, app: &str, rx: &Receiver<Option<Activity>>, report: impl Fn(Status)) {
    let mut connection: Option<Pipe> = None;
    let mut wanted: Option<Activity> = None;
    let mut last: Option<Instant> = None;
    loop {
        // Gösterecek bir şey varken Discord kapalıysa ara ara yeniden bak, yoksa uyu.
        let retry = wanted.is_some() && connection.is_none();
        match rx.recv_timeout(if retry { RETRY } else { Duration::from_secs(3600) }) {
            Ok(new) => wanted = new,
            Err(RecvTimeoutError::Timeout) if retry => {}
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        }
        // Şarkılar hızlı hızlı geçiliyorsa yalnızca sonuncusunu gönder.
        while let Some(rest) = last.and_then(|last| GAP.checked_sub(last.elapsed())) {
            match rx.recv_timeout(rest) {
                Ok(new) => wanted = new,
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        if connection.is_none() && wanted.is_none() {
            continue;
        }
        let outcome = match connection.take() {
            Some(open) => Ok(open),
            None => connect(pipe, app),
        };
        let outcome = outcome.and_then(|mut open| {
            last = Some(Instant::now());
            set_activity(&mut open, wanted.as_ref())?;
            Ok(open)
        });
        match outcome {
            Ok(open) => {
                connection = Some(open);
                report(Status::Connected);
            }
            Err(Failure::Gone) => report(Status::Closed),
            Err(Failure::Refused(why)) => {
                // Kimlik yanlış; kullanıcı düzeltince yeni bir `Discord` başlatılacak.
                report(Status::Refused(why));
                return;
            }
        }
    }
}

#[derive(Debug)]
enum Failure {
    /// Discord kapalı ya da bağlantı koptu.
    Gone,
    Refused(String),
}

impl From<io::Error> for Failure {
    fn from(_: io::Error) -> Self {
        Self::Gone
    }
}

const HANDSHAKE: u32 = 0;
const FRAME: u32 = 1;
const CLOSE: u32 = 2;
const PING: u32 = 3;
const PONG: u32 = 4;

#[cfg(windows)]
fn connect(pipe: &str, app: &str) -> Result<Pipe, Failure> {
    // Boruyu dinleyen program yalnızca kim olduğumuzu görebilsin, bizim adımıza iş yapamasın.
    const SECURITY_IDENTIFICATION: u32 = 0x1_0000;
    let open = |i: u32| {
        OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(format!("{pipe}{i}"))
            .ok()
    };
    // Birden çok Discord açıksa (PTB, Canary) her biri sıradaki numarayı alıyor.
    let mut file = (0..10).find_map(open).ok_or(Failure::Gone)?;
    write(&mut file, HANDSHAKE, &json!({ "v": 1, "client_id": app }))?;
    read(&mut file)?; // READY
    Ok(file)
}

#[cfg(unix)]
fn connect(_pipe: &str, app: &str) -> Result<Pipe, Failure> {
    let bases = [
        std::env::var_os("XDG_RUNTIME_DIR"),
        std::env::var_os("TMPDIR"),
        std::env::var_os("TMP"),
        Some("/tmp".into()),
    ];
    let mut stream = None;
    'outer: for base in bases.into_iter().flatten() {
        let dir = std::path::PathBuf::from(base);
        for i in 0..10 {
            if let Ok(s) = UnixStream::connect(dir.join(format!("discord-ipc-{i}"))) {
                stream = Some(s);
                break 'outer;
            }
        }
    }
    let mut stream = stream.ok_or(Failure::Gone)?;
    write(&mut stream, HANDSHAKE, &json!({ "v": 1, "client_id": app }))?;
    read(&mut stream)?; // READY
    Ok(stream)
}

fn set_activity(pipe: &mut (impl Read + Write), activity: Option<&Activity>) -> Result<(), Failure> {
    let args = json!({ "pid": std::process::id(), "activity": activity.map(Activity::to_json) });
    write(pipe, FRAME, &json!({ "cmd": "SET_ACTIVITY", "args": args, "nonce": "tini" }))?;
    let answer = read(pipe)?;
    if answer["evt"] == "ERROR" {
        let why = answer["data"]["message"].as_str().unwrap_or("bilinmeyen hata");
        return Err(Failure::Refused(why.to_owned()));
    }
    Ok(())
}

fn write(pipe: &mut impl Write, kind: u32, value: &Value) -> io::Result<()> {
    let text = value.to_string();
    let mut message = Vec::with_capacity(8 + text.len());
    message.extend_from_slice(&kind.to_le_bytes());
    message.extend_from_slice(&(text.len() as u32).to_le_bytes());
    message.extend_from_slice(text.as_bytes());
    pipe.write_all(&message) // tek seferde; Discord yarım mesajı anlamıyor
}

fn read(pipe: &mut (impl Read + Write)) -> Result<Value, Failure> {
    loop {
        let mut head = [0; 8];
        pipe.read_exact(&mut head)?;
        let [kind, length] = [0, 4].map(|at| {
            u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]])
        });
        if length > 1 << 20 {
            return Err(Failure::Gone); // Discord değil, başka bir şey
        }
        let mut body = vec![0; length as usize];
        pipe.read_exact(&mut body)?;
        let value: Value = serde_json::from_slice(&body).unwrap_or_default();
        match kind {
            FRAME => return Ok(value),
            PING => write(pipe, PONG, &value)?,
            CLOSE => {
                let why = value["message"].as_str().unwrap_or("bağlantı kapatıldı");
                return Err(Failure::Refused(why.to_owned()));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;

    /// Yazılanı saklayan, okunacakları önceden verilmiş sahte boru.
    #[derive(Default)]
    struct Fake {
        written: Vec<u8>,
        answers: VecDeque<u8>,
    }

    impl Read for Fake {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            self.answers.read(out)
        }
    }

    impl Write for Fake {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.written.write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn track() -> Track {
        Track {
            id: "abc".into(),
            title: "Oje".into(),
            artist: "D".into(),
            seconds: Some(260),
            thumb: Some("https://lh3.googleusercontent.com/x=w60-h60-l90-rj".into()),
            ..Track::default()
        }
    }

    #[test]
    fn sends_the_song_and_answers_pings() {
        let mut pipe = Fake::default();
        write(&mut pipe.answers, PING, &json!({ "x": 1 })).unwrap();
        write(&mut pipe.answers, FRAME, &json!({ "evt": null })).unwrap();
        set_activity(&mut pipe, Some(&Activity::new(&track(), 10.0, 1.0))).unwrap();

        let length = u32::from_le_bytes(pipe.written[4..8].try_into().unwrap()) as usize;
        assert_eq!(pipe.written[..4], [1, 0, 0, 0]);
        let sent: Value = serde_json::from_slice(&pipe.written[8..8 + length]).unwrap();
        let activity = &sent["args"]["activity"];
        assert_eq!((&sent["cmd"], &activity["type"]), (&json!("SET_ACTIVITY"), &json!(2)));
        assert_eq!(activity["details"], "Oje");
        assert_eq!(activity["state"], "D\u{200B}");
        assert_eq!(
            activity["assets"]["large_image"],
            "https://lh3.googleusercontent.com/x=w256-h256-p-l90-rj"
        );
        let times = &activity["timestamps"];
        assert_eq!(times["end"].as_u64().unwrap() - times["start"].as_u64().unwrap(), 260_000);
        assert_eq!(pipe.written[8 + length], PONG as u8);
    }

    #[test]
    fn wrong_ids_are_explained() {
        let mut pipe = Fake::default();
        let bye = json!({ "code": 4000, "message": "Invalid Client ID" });
        write(&mut pipe.answers, CLOSE, &bye).unwrap();
        assert!(matches!(read(&mut pipe), Err(Failure::Refused(why)) if why == "Invalid Client ID"));
    }

    #[test]
    fn only_real_changes_count() {
        let now = Activity::new(&track(), 10.0, 1.0);
        assert!(now.is_same(&Activity::new(&track(), 10.5, 1.0)));
        assert!(!now.is_same(&Activity::new(&track(), 60.0, 1.0)));
        assert_eq!(fit(&"a".repeat(200)).chars().count(), 128);

        // İki kat hızda şarkı yarı sürede biter.
        let fast = Activity::new(&track(), 10.0, 2.0);
        let length = |activity: &Activity| activity.end.unwrap() - activity.start;
        assert_eq!(length(&fast), length(&now) / 2);
    }

    /// Gerçek bir Windows borusu üstünden, Node ile yazılmış sahte Discord'la.
    #[test]
    #[ignore = "Node ister"]
    fn talks_through_a_real_pipe() {
        const SERVER: &str = r#"
            const send = (s, op, o) => { const b = Buffer.from(JSON.stringify(o)); const h = Buffer.alloc(8);
                h.writeUInt32LE(op, 0); h.writeUInt32LE(b.length, 4); s.write(Buffer.concat([h, b])); };
            require("net").createServer(s => s.on("data", d => {
                const m = JSON.parse(d.subarray(8)); const op = d.readUInt32LE(0);
                console.log(op == 0 ? "tanisma " + m.client_id : m.args.activity ? "sarki " + m.args.activity.details : "bos");
                send(s, 1, { cmd: m.cmd ?? "DISPATCH", evt: op == 0 ? "READY" : null });
            }).on("close", () => { console.log("kapandi"); process.exit(); }).on("error", () => {}))
              .listen("\\\\.\\pipe\\tini-deneme-ipc-2", () => console.log("hazir"));"#;
        use std::io::BufRead;
        let mut node = std::process::Command::new("node")
            .args(["-e", SERVER])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = io::BufReader::new(node.stdout.take().unwrap()).lines().map(Result::unwrap);
        assert_eq!(lines.next().unwrap(), "hazir");

        let (tx, rx) = mpsc::channel();
        let app = "123456789012345678".to_owned();
        let mut discord =
            Discord::start_on(r"\\.\pipe\tini-deneme-ipc-", app, move |status| tx.send(status).unwrap());
        discord.show(Some(Activity::new(&track(), 0.0, 1.0)));
        assert_eq!(lines.next().unwrap(), "tanisma 123456789012345678");
        assert_eq!(lines.next().unwrap(), "sarki Oje");
        assert_eq!(rx.recv_timeout(Duration::from_secs(3)), Ok(Status::Connected));
        // Hızlı geçilen şarkılardan yalnızca sonuncusu gitmeli.
        for title in ["bir", "iki", "son"] {
            let track = Track { id: title.into(), title: title.into(), ..track() };
            discord.show(Some(Activity::new(&track, 0.0, 1.0)));
        }
        assert_eq!(lines.next().unwrap(), "sarki son");
        discord.show(None);
        assert_eq!(lines.next().unwrap(), "bos");
        drop(discord);
        assert_eq!(lines.next().unwrap(), "kapandi");
        node.wait().unwrap();
    }
}
