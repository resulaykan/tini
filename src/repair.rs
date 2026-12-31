//! Şarkı adreslerini bulmak için gereken, Tını'yla gelmeyen iki program: yt-dlp ve Node.js.
//!
//! Girişsiz dinleyen bunlara çoğunlukla ihtiyaç duymaz. Giriş yapılınca ya da bir şarkı başka
//! türlü açılmayınca eksik olanı kurar; Tını böylece başka bilgisayarda tek dosyayla açılır.
//! Sonrasında da kendini onarır: YouTube bir şey değiştirince düzeltmesi yt-dlp'nin yeni
//! sürümüyle gelir.
//!
//! Resmi paketi indirir, yayımlanan SHA-256 özetiyle karşılaştırır, çalıştığını dener ve
//! ancak ondan sonra yerine koyar. Bir adım tutmazsa eskisi olduğu gibi kalır.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, RwLock, TryLockError};
use std::time::Duration;

use serde_json::Value;
#[cfg(windows)]
use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};

use crate::{resolver, solver};

const LATEST: &str = "https://api.github.com/repos/yt-dlp/yt-dlp/releases/latest";
/// Paketler yalnızca buralardan iner; yanıtta başka bir adres yazsa da oraya gidilmez.
const HOME: &str = "https://github.com/yt-dlp/yt-dlp/releases/download/";
const NODE_HOME: &str = "https://nodejs.org/dist/";
#[cfg(windows)]
const PACKAGE: &str = "yt-dlp_win.zip";
#[cfg(target_os = "macos")]
const PACKAGE: &str = "yt-dlp_macos.zip";
/// Node'un uzun süre desteklenen kolu; dosyada paketlerin adı ve özeti yazıyor.
#[cfg(windows)]
const NODE_LATEST: &str = "https://nodejs.org/dist/latest-v26.x/SHASUMS256.txt";
#[cfg(target_os = "macos")]
const NODE_LATEST: &str = "https://nodejs.org/dist/latest-v22.x/SHASUMS256.txt";
/// Daha eskisinde çözücüyü kapalı kutuda çalıştıran `--permission` olmayabilir.
#[cfg(windows)]
const OLDEST_NODE: u32 = 24;
#[cfg(target_os = "macos")]
const OLDEST_NODE: u32 = 22;
/// Bundan büyük bir şey bizim beklediğimiz paket değildir (bugünküler 24 ve 40 MB).
const LARGEST: u64 = 150 << 20;

/// yt-dlp çalışırken klasörü değiştirilmesin: çalıştıran okur, değiştiren yazar gibi kilitler.
pub static IN_USE: RwLock<()> = RwLock::new(());

/// İlk kurulum sürerken kilitli durur.
pub static SETTING_UP: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tool {
    YtDlp,
    Node,
}

impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Self::YtDlp => "yt-dlp",
            Self::Node => "Node.js",
        }
    }

    fn folder(self) -> &'static str {
        match self {
            Self::YtDlp => "yt-dlp",
            Self::Node => "node",
        }
    }

    pub fn exe(self) -> &'static str {
        #[cfg(windows)]
        {
            match self {
                Self::YtDlp => "yt-dlp.exe",
                Self::Node => "node.exe",
            }
        }
        #[cfg(not(windows))]
        {
            match self {
                Self::YtDlp => "yt-dlp",
                Self::Node => "node",
            }
        }
    }

    // Kurulurken kullanılan geçici adlar.
    fn old_name(self) -> String {
        format!("{}.eski", self.folder())
    }

    fn new_name(self) -> String {
        format!("{}.yeni", self.folder())
    }

    fn zip_name(self) -> String {
        format!("{}.zip.yeni", self.folder())
    }

    /// Bizim kurduğumuz kopya; varsa.
    pub fn own(self, data: &Path) -> Option<PathBuf> {
        Some(data.join(self.folder()).join(self.exe())).filter(|exe| exe.is_file())
    }

    /// PATH'teki kopya; varsa.
    pub fn on_path(self) -> Option<PathBuf> {
        let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default();
        #[cfg(target_os = "macos")]
        {
            if let Some(home) = std::env::var_os("HOME") {
                dirs.push(PathBuf::from(home).join(".local/bin"));
            }
            dirs.push(PathBuf::from("/opt/homebrew/bin"));
            dirs.push(PathBuf::from("/usr/local/bin"));
        }
        dirs.into_iter().map(|dir| dir.join(self.exe())).find(|exe| exe.is_file())
    }
}

/// Bu bilgisayarda olmayan, şarkı açmak için gereken programlar.
pub fn missing(data: &Path) -> Vec<Tool> {
    // Hazır çözücü varsa Node burada çalışmış demektir; her açılışta sürümünü sormayalım.
    let works = |node: PathBuf| {
        solver::was_built() || version_of(Tool::Node, &node).is_some_and(|v| numbers(&v).first() >= Some(&OLDEST_NODE))
    };
    let node = Tool::Node.own(data).is_some() || Tool::Node.on_path().is_some_and(works);
    let there = [(Tool::YtDlp, !resolver::yt_dlp_copies().is_empty()), (Tool::Node, node)];
    there.into_iter().filter(|(_, there)| !there).map(|(tool, _)| tool).collect()
}

/// İlk kurulum sürüyor mu?
pub fn is_setting_up() -> bool {
    matches!(SETTING_UP.try_lock(), Err(TryLockError::WouldBlock))
}

/// İlk kurulum sürüyorsa bitmesini bekler; arayüz thread'inden çağırma.
pub fn wait_for_setup() {
    drop(SETTING_UP.lock().unwrap_or_else(|e| e.into_inner()));
}

/// İndirmenin ne kadarı bitti? İndiren yazar, arayüz okur.
#[derive(Default)]
pub struct Progress {
    size: AtomicU64,
    done: AtomicU64,
}

impl Progress {
    pub fn expect(&self, size: u64) {
        self.size.store(size, Ordering::Relaxed);
    }

    /// Yüzde değiştiyse `true`.
    pub fn add(&self, bytes: u64) -> bool {
        let before = self.percent();
        self.done.fetch_add(bytes, Ordering::Relaxed);
        self.percent() != before
    }

    /// 0 ile 1 arasında; boy henüz bilinmiyorsa 0.
    pub fn share(&self) -> f32 {
        let size = self.size.load(Ordering::Relaxed).max(1);
        (self.done.load(Ordering::Relaxed) as f64 / size as f64).min(1.0) as f32
    }

    pub fn percent(&self) -> u32 {
        (self.share() * 100.0) as u32
    }

    pub fn megabytes(&self) -> u64 {
        self.size.load(Ordering::Relaxed).div_ceil(1 << 20)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    /// "2026.12.12"
    pub version: String,
    url: String,
    /// SHA-256, küçük harfle onaltılık.
    digest: String,
    pub size: u64,
}

impl Release {
    /// GitHub'ın yanıtından `package` adlı dosya. `home`: bundan başka yerden inmez.
    pub fn parse(page: &Value, home: &str, package: &str) -> Option<Self> {
        let version = page["tag_name"].as_str()?;
        let version = version.strip_prefix('v').unwrap_or(version);
        let asset = page["assets"].as_array()?.iter().find(|asset| asset["name"] == package)?;
        let url = asset["browser_download_url"].as_str().filter(|url| url.starts_with(home))?;
        let digest = asset["digest"].as_str()?.strip_prefix("sha256:")?;
        Self::checked(version, url.to_owned(), digest, asset["size"].as_u64()?)
    }

    /// Node'un özet dosyasından paketi. Boyu orada yazmıyor.
    fn parse_node(sums: &str, size: impl FnOnce(&str) -> Option<u64>) -> Option<Self> {
        #[cfg(windows)]
        let suffix = "-win-x64.zip";
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        let suffix = "-darwin-arm64.tar.gz";
        #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
        let suffix = "-darwin-x64.tar.gz";

        let (digest, version) = sums.lines().find_map(|line| {
            let (digest, file) = line.split_once(char::is_whitespace)?;
            Some((digest, file.trim().strip_prefix("node-v")?.strip_suffix(suffix)?))
        })?;
        let url = format!("{NODE_HOME}v{version}/node-v{version}{suffix}");
        let size = size(&url)?;
        Self::checked(version, url, digest, size)
    }

    fn checked(version: &str, url: String, digest: &str, size: u64) -> Option<Self> {
        let hex = digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit());
        let sound = hex && !numbers(version).is_empty() && (1..=LARGEST).contains(&size);
        sound.then(|| Self { version: version.to_owned(), url, digest: digest.to_lowercase(), size })
    }

    pub fn is_newer_than(&self, version: Option<&str>) -> bool {
        version.is_none_or(|version| is_newer(&self.version, version))
    }

    pub fn megabytes(&self) -> u64 {
        self.size.div_ceil(1 << 20)
    }
}

pub fn is_newer(version: &str, than: &str) -> bool {
    numbers(version) > numbers(than)
}

/// "2026.12.12" -> [2026, 12, 12]
fn numbers(version: &str) -> Vec<u32> {
    version.trim().split('.').map(str::parse).collect::<Result<_, _>>().unwrap_or_default()
}

pub fn latest(agent: &ureq::Agent, tool: Tool) -> Result<Release, String> {
    #[cfg(test)]
    if let Some((_, local)) = tests::LOCAL.lock().unwrap().iter().find(|(of, _)| *of == tool) {
        return Ok(local.clone());
    }
    let (place, address) = match tool {
        Tool::YtDlp => ("GitHub", LATEST),
        Tool::Node => ("nodejs.org", NODE_LATEST),
    };
    // GitHub adını söylemeyen programa yanıt vermiyor.
    let mut answer = agent.get(address).header("User-Agent", "Tini").call();
    let answer = answer.as_mut().map_err(|e| format!("{place} adresine ulaşılamadı: {e}"))?;
    let unread = |e: ureq::Error| format!("Yanıt okunamadı: {e}");
    let release = match tool {
        Tool::YtDlp => Release::parse(&answer.body_mut().read_json().map_err(unread)?, HOME, PACKAGE),
        Tool::Node => Release::parse_node(&answer.body_mut().read_to_string().map_err(unread)?, |url| {
            let head = agent.head(url).header("User-Agent", "Tini").call().ok()?;
            head.headers().get("content-length")?.to_str().ok()?.parse().ok()
        }),
    };
    release.ok_or_else(|| format!("{} paketi bulunamadı", tool.name()))
}

/// Bizim klasördeki yt-dlp'nin sürümü.
pub fn installed(data: &Path) -> Option<String> {
    let _reading = IN_USE.read().unwrap_or_else(|e| e.into_inner());
    version_of(Tool::YtDlp, &Tool::YtDlp.own(data)?)
}

fn version_of(tool: Tool, exe: &Path) -> Option<String> {
    let args: &[&str] = match tool {
        Tool::YtDlp => &["--ignore-config", "--version"],
        Tool::Node => &["--version"],
    };
    let output = quiet(Command::new(exe).args(args)).output().ok()?;
    let version = String::from_utf8_lossy(&output.stdout);
    let version = version.trim().trim_start_matches('v').to_owned(); // Node "v26.15.1" yazıyor
    (output.status.success() && !numbers(&version).is_empty()).then_some(version)
}

/// Konsol penceresi parlayıp sönmesin.
pub fn quiet(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(resolver::CREATE_NO_WINDOW);
    }
    command
}

/// Yarıda kalmış bir kurulumun artıklarını toplar. Açılışta, programlar kullanılmadan önce.
pub fn tidy(data: &Path) {
    for tool in [Tool::YtDlp, Tool::Node] {
        let (folder, old) = (data.join(tool.folder()), data.join(tool.old_name()));
        if old.is_dir() && !folder.exists() {
            let _ = fs::rename(&old, &folder); // tam değiştirirken kapanmış
        }
        let _ = fs::remove_dir_all(old);
        let _ = fs::remove_dir_all(data.join(tool.new_name()));
        let _ = fs::remove_file(data.join(tool.zip_name()));
    }
}

/// İndirir, denetler, yerine koyar. `changed`, inen yüzde değiştikçe çağrılır.
pub fn install(
    agent: &ureq::Agent,
    data: &Path,
    tool: Tool,
    release: &Release,
    progress: &Progress,
    changed: impl Fn(),
) -> Result<(), String> {
    let (zip, new) = (data.join(tool.zip_name()), data.join(tool.new_name()));
    let _ = fs::remove_dir_all(&new);
    let outcome = fs::create_dir_all(&new)
        .map_err(|e| format!("Klasör açılamadı: {e}"))
        .and_then(|()| download(agent, release, &zip, progress, changed))
        .and_then(|()| unpack(tool, data))
        .and_then(|()| match version_of(tool, &new.join(tool.exe())) {
            Some(version) if version == release.version => Ok(()),
            Some(version) => Err(format!("Paketten {version} sürümü çıktı")),
            None => Err(format!("İnen {} çalışmadı", tool.name())),
        })
        .and_then(|()| swap(tool, data));
    let _ = fs::remove_file(zip);
    let _ = fs::remove_dir_all(new);
    outcome
}

/// Hepsini yan yana kurar; biri olmazsa öbürü yine kurulur.
pub fn install_all(
    agent: &ureq::Agent,
    data: &Path,
    releases: &[(Tool, Release)],
    progress: &Progress,
    changed: impl Fn() + Sync,
) -> Result<(), String> {
    progress.expect(releases.iter().map(|(_, release)| release.size).sum());
    let changed = &changed;
    std::thread::scope(|scope| {
        let start = |(tool, release): &(Tool, Release)| {
            let (tool, release) = (*tool, release.clone());
            scope.spawn(move || install(agent, data, tool, &release, progress, changed))
        };
        let jobs: Vec<_> = releases.iter().map(start).collect();
        let ends = jobs.into_iter().map(|job| job.join().unwrap_or_else(|_| Err("Kurulum yarıda kaldı".into())));
        ends.fold(Ok(()), Result::and)
    })
}

/// Dosyayı indirir; boyu ya da özeti tutmazsa hata.
pub fn download(
    agent: &ureq::Agent,
    release: &Release,
    to: &Path,
    progress: &Progress,
    changed: impl Fn(),
) -> Result<(), String> {
    let failed = |e: String| format!("İndirilemedi: {e}");
    let answer = agent.get(&release.url).header("User-Agent", "Tini").call();
    let mut answer = answer.map_err(|e| failed(e.to_string()))?;
    let mut body = answer.body_mut().with_config().limit(release.size + 1).reader();
    let mut file = File::create(to).map_err(|e| failed(e.to_string()))?;
    let mut part = vec![0; 64 << 10];
    let mut size = 0;
    loop {
        let count = body.read(&mut part).map_err(|e| failed(e.to_string()))?;
        if count == 0 {
            break;
        }
        file.write_all(&part[..count]).map_err(|e| failed(e.to_string()))?;
        size += count as u64;
        if progress.add(count as u64) {
            changed();
        }
    }
    drop(file);
    if size != release.size {
        return Err(failed("bağlantı yarıda kesildi".into()));
    }
    if sha256(to)? != release.digest {
        return Err("İnen paket yayımlanan özetle uyuşmuyor; kurulmadı".into());
    }
    Ok(())
}

fn sha256(file: &Path) -> Result<String, String> {
    let file = File::open(file).map_err(|e| e.to_string())?;
    // SAFETY: dosyayı az önce biz yazdık; bu sırada başka yazan yok.
    let bytes = unsafe { memmap2::Mmap::map(&file) }.map_err(|e| e.to_string())?;
    #[cfg(windows)]
    let digest = {
        let mut digest = [0; 32];
        // SAFETY: iki dilim de çağrı boyunca yaşıyor; özet 32 bayt.
        let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, &bytes, &mut digest) };
        status.ok().map_err(|e| e.to_string())?;
        digest
    };
    #[cfg(not(windows))]
    let digest: [u8; 32] = {
        use sha2::{Digest, Sha256};
        Sha256::digest(&bytes).into()
    };
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

fn unpack(tool: Tool, data: &Path) -> Result<(), String> {
    let failed = |e: String| format!("Paket açılamadı: {e}");
    #[cfg(windows)]
    {
        let system = std::env::var_os("SystemRoot").map_or_else(|| r"C:\Windows".into(), PathBuf::from);
        let mut tar = Command::new(system.join(r"System32\tar.exe"));
        tar.current_dir(data).args(["-xf", &tool.zip_name(), "-C", &tool.new_name()]);
        if tool == Tool::Node {
            tar.args(["--strip-components", "1", "*/node.exe"]);
        }
        let output = quiet(&mut tar).output().map_err(|e| failed(e.to_string()))?;
        if output.status.success() {
            return Ok(());
        }
        Err(failed(String::from_utf8_lossy(&output.stderr).trim().to_owned()))
    }
    #[cfg(target_os = "macos")]
    {
        let mut cmd = if tool == Tool::YtDlp {
            let mut c = Command::new("/usr/bin/unzip");
            c.current_dir(data).args(["-q", "-o", &tool.zip_name(), "-d", &tool.new_name()]);
            c
        } else {
            let mut c = Command::new("/usr/bin/tar");
            c.current_dir(data).args([
                "-xzf",
                &tool.zip_name(),
                "-C",
                &tool.new_name(),
                "--strip-components=2",
                "*/bin/node",
            ]);
            c
        };
        let output = cmd.output().map_err(|e| failed(e.to_string()))?;
        if !output.status.success() {
            return Err(failed(String::from_utf8_lossy(&output.stderr).trim().to_owned()));
        }
        // yt-dlp_macos.zip içindeki ikili dosya "yt-dlp_macos" adıyla çıkar; "yt-dlp" olarak bağla.
        let extracted_dir = data.join(tool.new_name());
        let macos_bin = extracted_dir.join("yt-dlp_macos");
        let exe_path = extracted_dir.join(tool.exe());
        if tool == Tool::YtDlp && macos_bin.is_file() && !exe_path.exists() {
            let _ = fs::rename(&macos_bin, &exe_path);
        }
        // macOS'ta çıkarılan ikili dosyanın çalıştırma izni olsun ve karantina bayrağı temizlensin.
        use std::os::unix::fs::PermissionsExt;
        if exe_path.is_file() {
            let _ = fs::set_permissions(&exe_path, fs::Permissions::from_mode(0o755));
        }
        let _ = Command::new("/usr/bin/xattr").args(["-cr"]).arg(&extracted_dir).output();
        Ok(())
    }
}

/// Yeni klasörü eskisinin yerine koyar; olmazsa eskisini geri getirir.
fn swap(tool: Tool, data: &Path) -> Result<(), String> {
    let (folder, old, new) = (data.join(tool.folder()), data.join(tool.old_name()), data.join(tool.new_name()));
    let _writing = IN_USE.write().unwrap_or_else(|e| e.into_inner());
    let _ = fs::remove_dir_all(&old);
    let failed = |e: std::io::Error| format!("{} klasörü değiştirilemedi: {e}", tool.name());
    let there = folder.exists();
    if there {
        rename(&folder, &old).map_err(failed)?;
    }
    if let Err(e) = rename(&new, &folder) {
        if there {
            let _ = rename(&old, &folder);
        }
        return Err(failed(e));
    }
    let _ = fs::remove_dir_all(old);
    Ok(())
}

/// Yeni yazılan dosyalara virüs tarayıcısı bir süre dokunuyor; birkaç kez dene.
pub fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut outcome = fs::rename(from, to);
    for _ in 0..10 {
        if outcome.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(300));
        outcome = fs::rename(from, to);
    }
    outcome
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use serde_json::json;

    /// Denemede internetteki yerine kurulacak paketler.
    pub static LOCAL: Mutex<Vec<(Tool, Release)>> = Mutex::new(Vec::new());

    /// Aynı paket, ama indirileceği yere ulaşılamıyor.
    pub fn out_of_reach(release: &Release) -> Release {
        Release { url: "http://127.0.0.1:9/paket.zip".into(), ..release.clone() }
    }

    fn page(url: &str) -> Value {
        json!({ "tag_name": "2027.01.05", "assets": [
            { "name": "yt-dlp.exe", "size": 5 },
            { "name": PACKAGE, "size": 1_500_000, "browser_download_url": url,
              "digest": format!("sha256:{}", "AB".repeat(32)) },
        ]})
    }

    #[test]
    fn reads_only_the_official_package() {
        let parse = |page: &Value| Release::parse(page, HOME, PACKAGE);
        let release = parse(&page(&format!("{HOME}2027.01.05/{PACKAGE}"))).unwrap();
        assert_eq!((release.version.as_str(), release.megabytes()), ("2027.01.05", 2));
        assert_eq!(release.digest, "ab".repeat(32));
        assert!(parse(&page("https://example.com/yt-dlp_win.zip")).is_none());
        let mut nameless = page(HOME);
        nameless["assets"][1]["digest"] = Value::Null;
        assert!(parse(&nameless).is_none(), "özeti olmayan paket kurulmamalı");
    }

    #[test]
    fn finds_node_in_the_digest_file() {
        let (right, wrong) = ("cd".repeat(32), "ef".repeat(32));
        #[cfg(windows)]
        let suffix = "-win-x64.zip";
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        let suffix = "-darwin-arm64.tar.gz";
        #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
        let suffix = "-darwin-x64.tar.gz";

        let sums = format!(
            "{wrong}  node-v26.15.1-win-x64.7z\n\
             {right}  node-v26.15.1{suffix}\n{wrong}  win-x64/node.exe\n"
        );
        let expected_url = format!("https://nodejs.org/dist/v26.15.1/node-v26.15.1{suffix}");
        let release = Release::parse_node(&sums, |url| {
            assert_eq!(url, expected_url);
            Some(41_382_715)
        });
        let release = release.unwrap();
        assert_eq!((release.version.as_str(), release.digest), ("26.15.1", right));
        // Adı değiştirilmiş bir satır bizi başka bir adrese götürmemeli.
        let sly = format!("{wrong}  node-v../../x{suffix}\n");
        assert!(Release::parse_node(&sly, |_| Some(5)).is_none());
        assert!(Release::parse_node(&sums, |_| None).is_none(), "boyu bilinmeyen paket inmemeli");
    }

    #[test]
    fn compares_versions() {
        let release = Release::parse(&page(HOME), HOME, PACKAGE).unwrap();
        assert!(release.is_newer_than(Some("2026.12.12")) && release.is_newer_than(None));
        assert!(release.is_newer_than(Some("2027.01.04")));
        assert!(!release.is_newer_than(Some("2027.01.05")) && !release.is_newer_than(Some("2027.01.05.1")));
    }

    #[test]
    fn progress_counts_both_downloads() {
        let progress = Progress::default();
        assert_eq!((progress.percent(), progress.share()), (0, 0.0));
        progress.expect(400);
        assert!(!progress.add(3) && progress.add(1), "yalnızca yüzde değişince haber vermeli");
        assert!(progress.add(396) && progress.percent() == 100);
    }

    #[test]
    fn half_finished_update_is_undone() {
        for tool in [Tool::YtDlp, Tool::Node] {
            let name = format!("tini-onar-{}-{}", tool.folder(), std::process::id());
            let data = std::env::temp_dir().join(name);
            fs::create_dir_all(data.join(tool.old_name())).unwrap();
            fs::create_dir_all(data.join(tool.new_name())).unwrap();
            fs::write(data.join(tool.old_name()).join(tool.exe()), "eski").unwrap();
            fs::write(data.join(tool.zip_name()), "yarım").unwrap();
            tidy(&data);
            assert_eq!(fs::read_to_string(tool.own(&data).unwrap()).unwrap(), "eski");
            assert_eq!(fs::read_dir(&data).unwrap().count(), 1, "artık kaldı");
            fs::remove_dir_all(data).unwrap();
        }
    }

    /// Bilgisayardaki programı resmi paketteki düzeniyle paketleyip kendi sunucumuzdan
    /// yayımlar; bir şey indirmez.
    pub fn publish(tool: Tool, work: &Path, body: impl FnOnce(&mut Vec<u8>)) -> Release {
        let name = format!("paket-{}.zip", tool.folder());
        let zip = work.join(&name);
        let mut tar = Command::new(r"C:\Windows\System32\tar.exe");
        tar.current_dir(work).args(["-a", "-cf", &name]);
        let version = match tool {
            Tool::YtDlp => {
                let home = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join(r"Tini\yt-dlp");
                tar.arg("-C").arg(&home).args([tool.exe(), "_internal"]);
                version_of(tool, &home.join(tool.exe()))
            }
            Tool::Node => {
                let exe = tool.on_path().expect("bilgisayarda Node yok");
                let version = version_of(tool, &exe);
                let top = format!("node-v{}-win-x64", version.as_deref().unwrap_or_default());
                let inner = work.join("paket").join(&top);
                fs::create_dir_all(inner.join("node_modules/npm")).unwrap();
                fs::write(inner.join("node_modules/npm/index.js"), "// gerekmeyen dosya").unwrap();
                fs::copy(exe, inner.join(tool.exe())).unwrap();
                tar.args(["-C", "paket", &top]);
                version
            }
        };
        let version = version.expect("bilgisayardaki kopya çalışmıyor");
        assert!(quiet(&mut tar).status().unwrap().success());
        let _ = fs::remove_dir_all(work.join("paket"));
        let bytes = fs::read(&zip).unwrap();
        fs::remove_file(zip).unwrap();
        serve(version, bytes, body)
    }

    /// Dosyayı bir kez veren küçük sunucu. `body` yolda bozulmasını taklit eder.
    pub fn serve(version: String, mut bytes: Vec<u8>, body: impl FnOnce(&mut Vec<u8>)) -> Release {
        let file = std::env::temp_dir().join(format!("tini-ozet-{}-{}", std::process::id(), bytes.len()));
        fs::write(&file, &bytes).unwrap();
        let digest = sha256(&file).unwrap();
        fs::remove_file(file).unwrap();
        let size = bytes.len() as u64;
        body(&mut bytes);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/paket.zip", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0; 4096]);
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len());
            let _ = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(&bytes));
        });
        Release { version, url, digest, size }
    }

    #[test]
    #[ignore = "bilgisayarda kurulu yt-dlp ve Node ister"]
    fn installs_and_refuses_broken_packages() {
        // Kullanıcı adında Türkçe harf ve boşluk olan bilgisayar.
        let data = std::env::temp_dir().join(format!("tini kur Şığ 音 {}", std::process::id()));
        let own = data.join(Tool::YtDlp.folder());
        fs::create_dir_all(&own).unwrap();
        fs::write(own.join(Tool::YtDlp.exe()), "eski").unwrap();
        let agent = crate::http_agent();
        let install = |tool, release: &Release| install(&agent, &data, tool, release, &Progress::default(), || ());
        // Yolda bir baytı değişen, yarıda kesilen ve başka sürüm çıkan paket kurulmamalı.
        let half = |bytes: &mut Vec<u8>| bytes[1000] ^= 1;
        let error = install(Tool::YtDlp, &publish(Tool::YtDlp, &data, half)).unwrap_err();
        assert!(error.contains("özetle uyuşmuyor"), "{error}");
        let cut = |bytes: &mut Vec<u8>| bytes.truncate(100_000);
        let error = install(Tool::YtDlp, &publish(Tool::YtDlp, &data, cut)).unwrap_err();
        assert!(error.contains("yarıda kesildi"), "{error}");
        let good = publish(Tool::YtDlp, &data, |_| ());
        let error = install(Tool::YtDlp, &Release { version: "2099.01.01".into(), ..good }).unwrap_err();
        assert!(error.contains("sürümü çıktı"), "{error}");
        assert_eq!(fs::read_to_string(own.join(Tool::YtDlp.exe())).unwrap(), "eski");
        // Sağlam paketler.
        for tool in [Tool::YtDlp, Tool::Node] {
            let good = publish(tool, &data, |_| ());
            install(tool, &good).unwrap();
            assert_eq!(version_of(tool, &tool.own(&data).unwrap()), Some(good.version));
        }
        assert!(own.join("_internal/yt_dlp_ejs/yt/solver/core.min.js").is_file());
        let mut names: Vec<_> = fs::read_dir(&data).unwrap().map(|e| e.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, ["node", "yt-dlp"], "artık kaldı");
        assert_eq!(fs::read_dir(data.join("node")).unwrap().count(), 1, "node.exe'den başkası da çıkmış");
        fs::remove_dir_all(data).unwrap();
    }

    /// Yayın yerlerinin yanıtı hâlâ okunuyor mu, paketlerin adresi açılıyor mu? Paketleri indirmez.
    #[test]
    #[ignore = "internet ister"]
    fn finds_the_latest_release() {
        let agent = crate::http_agent();
        for tool in [Tool::YtDlp, Tool::Node] {
            let release = latest(&agent, tool).unwrap();
            println!("{} {} · {} MB", tool.name(), release.version, release.megabytes());
            let answer = agent.get(&release.url).header("Range", "bytes=0-1").call().unwrap();
            assert_eq!(answer.status(), 206);
            let total = answer.headers()["content-range"].to_str().unwrap().rsplit('/').next().unwrap();
            assert_eq!(total.parse(), Ok(release.size));
        }
    }
}
