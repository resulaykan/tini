//! YouTube'un ses adreslerindeki iki karıştırılmış parçayı (`n` ve `sig`) çözer.
//!
//! Çözüm, YouTube'un oynatıcı kodunun içinde duruyor ve o kod birkaç günde bir değişiyor.
//! İçinden doğru iki fonksiyonu bulmayı yt-dlp'nin yanında gelen `ejs` betiği biliyor.
//! yt-dlp bunu her şarkıda baştan yapıyor (1 sn+). Biz sürüm başına bir kez yapıp
//! sonucu dosyaya yazıyoruz; şarkı başına kalan iş, o dosyayı Node ile çalıştırmak.
//!
//! Çalışan kod internetten geldiği için Node'u `--permission` ile açıyoruz: diske,
//! ağa ve başka programlara erişemiyor, yalnızca kendi dosyasını okuyabiliyor.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::repair::Tool;
use crate::session;

const PREFIX: &str = "cozucu-";
const TIMEOUT: Duration = Duration::from_secs(5);
/// Dosya bundan gençse yenisi çıkmış mı diye bakılmaz; eski sürümler günlerce çalışıyor.
const CHECK_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// Hazır çözücü. `None`: henüz hazır değil ya da iş görmediği anlaşıldı.
static READY: Mutex<Option<Solver>> = Mutex::new(None);

#[derive(Clone, Debug, PartialEq)]
pub struct Solver {
    file: PathBuf,
    /// Oynatıcı kodunun sürüm damgası. İstekte bunu söyleyince YouTube adresi
    /// bizim çözebileceğimiz biçimde karıştırıyor.
    pub timestamp: u32,
}

/// Uygulama açılırken bir kez, arka planda çağrılır.
pub fn prepare(agent: &ureq::Agent) {
    // Önce eldekiyle başla ki ilk şarkı beklemesin, sonra yenisi çıkmış mı diye bak.
    let old = newest_file();
    READY.lock().unwrap().clone_from(&old);
    let age = old.as_ref().and_then(|o| fs::metadata(&o.file).ok()?.modified().ok()?.elapsed().ok());
    if age.is_some_and(|age| age < CHECK_AFTER) {
        return;
    }
    if let Ok(fresh) = update(agent)
        && Some(&fresh) != old.as_ref()
    {
        *READY.lock().unwrap() = Some(fresh);
        if let Some(old) = old {
            let _ = fs::remove_file(old.file);
        }
    }
}

/// Bu bilgisayarda daha önce çözücü hazırlandı mı?
pub fn was_built() -> bool {
    newest_file().is_some()
}

pub fn ready() -> Option<Solver> {
    READY.lock().unwrap().clone()
}

/// Çözdüğü adresleri YouTube reddediyor: at ve baştan hazırla. Yenisi de hemen
/// reddedilirse uygulama kapanana kadar yt-dlp'yle devam edilir.
pub fn replace(agent: ureq::Agent) {
    const AGAIN_AFTER: Duration = Duration::from_secs(10 * 60);
    static REPLACED: Mutex<Option<Instant>> = Mutex::new(None);
    if let Some(solver) = READY.lock().unwrap().take() {
        let _ = fs::remove_file(solver.file);
    }
    let mut replaced = REPLACED.lock().unwrap();
    if replaced.is_none_or(|at| at.elapsed() > AGAIN_AFTER) {
        *replaced = Some(Instant::now());
        thread::spawn(move || prepare(&agent));
    }
}

/// yt-dlp yenilendi: onunla gelen betikle baştan hazırlar.
pub fn renew(agent: &ureq::Agent) {
    if let Some(solver) = READY.lock().unwrap().take() {
        let _ = fs::remove_file(solver.file);
    }
    prepare(agent);
}

fn update(agent: &ureq::Agent) -> Result<Solver, String> {
    let get = |url: &str| -> Result<String, String> {
        let mut response = agent.get(url).call().map_err(|e| e.to_string())?;
        let body = response.body_mut().with_config().limit(20 << 20);
        body.read_to_string().map_err(|e| e.to_string())
    };
    let page = get("https://www.youtube.com/iframe_api")?;
    let version = player_version(&page).ok_or("oynatıcı sürümü bulunamadı")?;
    // Aynı sürümün televizyon gibi cihazlar için başka hâlleri de var; imzaları farklı.
    let player = get(&format!(
        "https://www.youtube.com/s/player/{version}/player_ias.vflset/en_US/base.js"
    ))?;
    let timestamp = signature_timestamp(&player).ok_or("sürüm damgası bulunamadı")?;
    build(version, timestamp, &player)
}

/// Oynatıcı kodundan yalnızca iki fonksiyonu dışarı veren bir program üretir.
fn build(version: &str, timestamp: u32, player: &str) -> Result<Solver, String> {
    let scripts = session::data_dir().join("yt-dlp/_internal/yt_dlp_ejs/yt/solver");
    let script = |name: &str| fs::read_to_string(scripts.join(name)).map_err(|e| e.to_string());
    let (lib, core) = (script("lib.min.js")?, script("core.min.js")?);
    let request = json!({
        "type": "player", "player": player, "requests": [], "output_preprocessed": true,
    });
    let source = format!(
        "{lib}\nObject.assign(globalThis, lib); globalThis.require = name => lib[name];\n{core}\n\
         process.stdout.write(jsc.default({request}).preprocessed_player);"
    );
    let node = Node::start(&["--permission", "-"])?;
    let functions = node.finish(&source, Duration::from_secs(20))?;
    let program = format!(
        "const _result = {{ n: null, sig: null }};\n\
         (function (_result) {{ {functions}\n}})(_result);\n\
         let text = '';\n\
         process.stdin.on('data', part => text += part).on('end', () => {{\n\
           const {{ n, sig }} = JSON.parse(text);\n\
           process.stdout.write(JSON.stringify({{\n\
             n: n && _result.n(n), sig: sig && _result.sig(sig) }}));\n\
         }});\n"
    );
    // Yarım yazılmış dosya kalmasın: önce başka adla yaz, sonra adını değiştir.
    let file = session::data_dir().join(format!("{PREFIX}{version}-{timestamp}.js"));
    let partial = file.with_extension("yarim");
    fs::write(&partial, program)
        .and_then(|()| fs::rename(&partial, &file))
        .map_err(|e| e.to_string())?;
    Ok(Solver { file, timestamp })
}

impl Solver {
    /// Node'u başlatır ama beklemez. Açılması 0,2 sn sürüyor; YouTube'a istek yoldayken
    /// arkada hazırlanmış olur.
    pub fn start(&self) -> Result<Running, String> {
        let file = self.file.to_string_lossy().into_owned();
        Node::start(&["--permission", &format!("--allow-fs-read={file}"), &file]).map(Running)
    }
}

pub struct Running(Node);

pub struct Solved {
    pub n: Option<String>,
    pub signature: Option<String>,
}

impl Running {
    pub fn solve(self, n: Option<&str>, signature: Option<&str>) -> Result<Solved, String> {
        let answer = self.0.finish(&json!({ "n": n, "sig": signature }).to_string(), TIMEOUT)?;
        let answer: Value = serde_json::from_str(&answer).map_err(|e| e.to_string())?;
        let text = |name: &str| answer[name].as_str().map(str::to_owned);
        let solved = Solved { n: text("n"), signature: text("sig") };
        if solved.n.is_some() == n.is_some() && solved.signature.is_some() == signature.is_some() {
            Ok(solved)
        } else {
            Err("adres çözülemedi".into())
        }
    }
}

struct Node(Child);

impl Node {
    fn start(args: &[&str]) -> Result<Self, String> {
        let exe = Tool::Node
            .own(&session::data_dir())
            .or_else(|| Tool::Node.on_path())
            .unwrap_or_else(|| "node".into());
        let mut command = Command::new(exe);
        command.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(crate::resolver::CREATE_NO_WINDOW);
        }
        command.spawn().map(Self).map_err(|e| format!("Node çalıştırılamadı: {e}"))
    }

    /// Girdiyi verip çıktının tamamını bekler; süre dolarsa vazgeçer.
    fn finish(mut self, input: &str, timeout: Duration) -> Result<String, String> {
        let mut output = self.0.stdout.take().ok_or("Node çıktısı yok")?;
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut text = String::new();
            let _ = tx.send(output.read_to_string(&mut text).map(|_| text));
        });
        let mut stdin = self.0.stdin.take().ok_or("Node girdisi yok")?;
        stdin.write_all(input.as_bytes()).map_err(|e| e.to_string())?;
        drop(stdin); // girdinin bittiğini böyle anlıyor
        match rx.recv_timeout(timeout) {
            Ok(Ok(text)) if !text.is_empty() => Ok(text),
            Ok(_) => Err("çözücü yanıt vermedi".into()),
            Err(_) => Err("çözücü çok uzun sürdü".into()),
        }
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        // Çoktan bitmişse ikisi de anında döner.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn newest_file() -> Option<Solver> {
    let files = fs::read_dir(session::data_dir()).ok()?.flatten().filter_map(|entry| {
        let timestamp = file_timestamp(&entry.path())?;
        Some(Solver { file: entry.path(), timestamp })
    });
    files.max_by_key(|solver| solver.timestamp)
}

/// "cozucu-e03ac44d-20802.js" -> 20802
fn file_timestamp(path: &Path) -> Option<u32> {
    let name = path.file_name()?.to_str()?.strip_prefix(PREFIX)?.strip_suffix(".js")?;
    name.split_once('-')?.1.parse().ok()
}

/// `…\/s\/player\/e03ac44d\/www-widgetapi…` içindeki sekiz haneli sürüm.
fn player_version(page: &str) -> Option<&str> {
    let mut parts = page.split("player");
    parts.next();
    parts.find_map(|rest| {
        let version = rest.trim_start_matches(['\\', '/']).get(..8)?;
        version.chars().all(|c| c.is_ascii_hexdigit()).then_some(version)
    })
}

fn signature_timestamp(player: &str) -> Option<u32> {
    ["signatureTimestamp:", "sts:"].iter().find_map(|name| {
        player.split(name).skip(1).find_map(|rest| rest.trim_start().get(..5)?.parse().ok())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_player_version() {
        let page = r"var scriptUrl = 'https:\/\/www.youtube.com\/s\/player\/e03ac44d\/www-widgetapi.vflset\/x.js'";
        assert_eq!(player_version(page), Some("e03ac44d"));
        assert_eq!(player_version("player player/kisa"), None);
    }

    #[test]
    fn finds_the_signature_timestamp() {
        assert_eq!(signature_timestamp("a={signatureTimestamp:20802,b:1}"), Some(20802));
        assert_eq!(signature_timestamp("x.sts:abcde;y.sts:20650,"), Some(20650));
        assert_eq!(signature_timestamp("sts:"), None);
    }

    #[test]
    fn reads_the_file_name() {
        assert_eq!(file_timestamp(Path::new("C:/a/cozucu-e03ac44d-20802.js")), Some(20802));
        assert_eq!(file_timestamp(Path::new("C:/a/cozucu-e03ac44d-20802.yarim")), None);
        assert_eq!(file_timestamp(Path::new("C:/a/oturum.bin")), None);
    }
}
