//! Yabancı şarkı sözlerinin Türkçesi.
//!
//! Çeviriyi MyMemory'nin herkese açık adresi yapıyor. Üyeliksiz günde 5000 harf hakkı var,
//! e-posta adresi verilirse 50.000; idareli gitmek için tekrarlanan satırlar bir kez soruluyor,
//! çevrilen sözler de saklanıyor. Servise satırlar, bir de kullanıcı yazdıysa e-postası gider:
//! şarkının adı ve hesap gitmez.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use serde_json::{Value, json};
use sha1::{Digest, Sha1};

use crate::memory;

const ADDRESS: &str = "https://api.mymemory.translated.net/get";
const FOLDER: &str = "ceviriler";
/// Servis bir seferde 500 bayt alıyor.
const MOST: usize = 480;
const FULL: &str = "Bugünkü ücretsiz çeviri hakkı doldu; yarın yeniden çevirir.";
const FULL_WITHOUT_EMAIL: &str =
    "Bugünkü çeviri hakkı doldu. Ayarlar > Oynatma'ya e-posta yazarsan 10 katına çıkar.";
const REFUSED: &str = "MyMemory e-posta adresini kabul etmedi; Ayarlar > Oynatma'dan düzelt.";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Translation {
    /// Her satırın Türkçesi; çevrilecek bir şey yoksa boş.
    pub lines: Vec<String>,
    /// Bir kısmı çevrilemediyse nedeni.
    pub problem: Option<String>,
}

/// Sözler zaten Türkçe mi? Boşuna sormamak için kabaca bakıyoruz: ğ, ş, ı Türkçede her
/// satırda geçer, başka dillerde neredeyse hiç. (Azerice de kullanıyor ama onda ə var.)
pub fn is_turkish<'a>(lines: impl IntoIterator<Item = &'a str>) -> bool {
    let (mut letters, mut ours) = (0, 0);
    for letter in lines.into_iter().flat_map(str::chars).filter(|c| c.is_alphabetic()) {
        match letter {
            'ə' | 'Ə' => return false,
            'ğ' | 'Ğ' | 'ş' | 'Ş' | 'ı' | 'İ' => ours += 1,
            _ => {}
        }
        letters += 1;
    }
    ours * 50 > letters
}

/// Adres yazılıp bitmiş mi? Yarım kalmış adres servise gönderilmez.
pub fn is_email(text: &str) -> bool {
    let Some((name, domain)) = text.split_once('@') else { return false };
    let Some((site, ending)) = domain.rsplit_once('.') else { return false };
    let sound = |part: &str| !part.is_empty() && !part.starts_with('.') && !part.ends_with('.');
    let ending = ending.len() >= 2 && ending.chars().all(|c| c.is_ascii_alphabetic());
    let site = sound(site) && site.chars().all(|c| c.is_ascii_alphanumeric() || ".-".contains(c));
    ending && site && sound(name) && name.chars().all(|c| c.is_ascii_graphic())
}

/// `email` verilirse günlük hak 10 katına çıkar.
pub fn translate(
    agent: &ureq::Agent,
    folder: &Path,
    email: Option<&str>,
    lines: &[String],
) -> Result<Translation, String> {
    let folder = folder.join(FOLDER);
    let unique = unique(lines);
    let name = Sha1::digest(unique.join("\n")).iter().map(|b| format!("{b:02x}")).collect::<String>();
    let name = format!("{name}.json");
    let saved = fs::read_to_string(folder.join(&name)).ok();
    let saved = saved.and_then(|text| serde_json::from_str::<Vec<String>>(&text).ok());
    if let Some(saved) = saved.filter(|saved| saved.len() == unique.len()) {
        return Ok(Translation { lines: spread(lines, &unique, &saved), problem: None });
    }

    let mut done = Vec::with_capacity(unique.len());
    let mut problem = None;
    for chunk in chunks(&unique) {
        match ask(agent, email, chunk) {
            Ok(texts) => done.extend(texts),
            Err(e) if done.is_empty() => return Err(e),
            Err(e) => {
                problem = Some(e);
                break;
            }
        }
    }
    if problem.is_none() {
        let _ = memory::write(&folder, &name, &json!(done).to_string());
    }
    done.resize(unique.len(), String::new());
    Ok(Translation { lines: spread(lines, &unique, &done), problem })
}

/// Çevrilecek satırlar, her biri bir kez.
fn unique(lines: &[String]) -> Vec<&str> {
    let mut unique = Vec::new();
    for line in lines.iter().map(|line| line.trim()) {
        if line.chars().any(char::is_alphabetic) && !unique.contains(&line) {
            unique.push(line);
        }
    }
    unique
}

/// Bir kez çevrilen satırı, geçtiği her yere koyar.
fn spread(lines: &[String], unique: &[&str], done: &[String]) -> Vec<String> {
    let known = unique.iter().copied().zip(done).collect::<HashMap<_, _>>();
    let same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
    let find = |line: &String| known.get(line.trim()).filter(|text| !same(text, line.trim()));
    lines.iter().map(|line| find(line).map_or_else(String::new, |text| text.to_string())).collect()
}

/// Satırları, birlikte servisin sınırına sığacak öbeklere böler.
fn chunks<'a, 'b>(lines: &'b [&'a str]) -> Vec<&'b [&'a str]> {
    let (mut chunks, mut from, mut size) = (Vec::new(), 0, 0);
    for (i, line) in lines.iter().enumerate() {
        if size + line.len() + 1 > MOST && i > from {
            chunks.push(&lines[from..i]);
            (from, size) = (i, 0);
        }
        size += line.len() + 1;
    }
    chunks.extend(Some(&lines[from..]).filter(|rest| !rest.is_empty()));
    chunks
}

fn ask(agent: &ureq::Agent, email: Option<&str>, lines: &[&str]) -> Result<Vec<String>, String> {
    let text = lines.join("\n");
    if text.len() > 500 {
        return Ok(vec![String::new(); lines.len()]); // tek satırı bile sığmıyor
    }
    let full = if email.is_some() { FULL } else { FULL_WITHOUT_EMAIL };
    let request = agent.get(ADDRESS).query("q", &text).query("langpair", "Autodetect|tr");
    let mut answer = request.query_pairs(email.map(|email| ("de", email))).call().map_err(|e| match e {
        ureq::Error::StatusCode(429) => full.to_owned(),
        e => format!("Çeviri servisine ulaşılamadı: {e}"),
    })?;
    let answer: Value = answer.body_mut().read_json().map_err(|e| format!("Çeviri okunamadı: {e}"))?;
    let texts = read(&answer, lines.len(), full)?;
    if texts.is_empty() && lines.len() > 1 {
        // Satırları karıştırmış; ikiye bölünce hangisi hangisi belli olur.
        let (first, second) = lines.split_at(lines.len() / 2);
        return Ok([ask(agent, email, first)?, ask(agent, email, second)?].concat());
    }
    Ok(texts)
}

/// Yanıttaki satırlar; sayıları tutmuyorsa boş. `full`: hak dolduysa söylenecek söz.
fn read(answer: &Value, count: usize, full: &str) -> Result<Vec<String>, String> {
    // Sayı bazen yazı olarak geliyor.
    let status = &answer["responseStatus"];
    let status = status.as_u64().or_else(|| status.as_str()?.parse().ok()).unwrap_or(0);
    let text = answer["responseData"]["translatedText"].as_str().unwrap_or_default();
    if status == 403 && text.contains("DISTINCT LANGUAGES") {
        return Ok(vec![String::new(); count]); // zaten Türkçe
    }
    if status == 403 && text.contains("INVALID EMAIL") {
        return Err(REFUSED.into());
    }
    // Hakkın dolduğunu bazen çevirinin yerine yazıyor.
    if status == 429 || answer["quotaFinished"] == true || text.starts_with("MYMEMORY WARNING") {
        return Err(full.into());
    }
    if status != 200 || text.is_empty() {
        return Err("Çeviri servisi yanıt vermedi.".into());
    }
    let lines = text.trim().lines().map(|line| plain(line.trim())).collect::<Vec<_>>();
    Ok(if lines.len() == count { lines } else { Vec::new() })
}

/// Servis kimi işaretleri web sayfasındaki gibi yazıyor.
fn plain(text: &str) -> String {
    let pairs = [("&#39;", "'"), ("&#10;", " "), ("&quot;", "\""), ("&lt;", "<"), ("&gt;", ">"), ("&amp;", "&")];
    pairs.iter().fold(text.to_owned(), |text, (code, sign)| text.replace(code, sign))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|line| (*line).to_owned()).collect()
    }

    #[test]
    fn knows_turkish() {
        assert!(is_turkish(["Kapıyı açık bıraktım", "rüzgâr içeri girdi"]));
        assert!(!is_turkish(["I left the door open", "and the wind came in"]));
        assert!(!is_turkish(["Dejé la puerta abierta"]) && !is_turkish(["♪"]) && !is_turkish([]));
        assert!(!is_turkish(["Qapını açıq qoydum, külək içəri girdi"]));
    }

    #[test]
    fn knows_finished_addresses() {
        for good in ["deneme@example.com", "a.b+c_d@posta.example.com.tr", "x@y-z.org"] {
            assert!(is_email(good), "{good}");
        }
        for bad in [
            "", "deneme", "deneme@", "@example.com", "deneme@example", "deneme@example.", "deneme@example.c",
            "deneme@.com", "deneme.@example.com", "iki@tane@example.com", "ışık@example.com", "a b@example.com",
        ] {
            assert!(!is_email(bad), "{bad}");
        }
    }

    #[test]
    fn repeats_are_asked_once() {
        let lines = owned(&["Rain", "♪", "Sun ", "Rain", "", "La la"]);
        let unique = unique(&lines);
        assert_eq!(unique, ["Rain", "Sun", "La la"]);
        let done = owned(&["Yağmur", "Güneş", "la la"]);
        assert_eq!(spread(&lines, &unique, &done), ["Yağmur", "", "Güneş", "Yağmur", "", ""]);
    }

    #[test]
    fn chunks_fit_the_limit() {
        let long = "x".repeat(200);
        let huge = "y".repeat(900);
        let lines = [&*long, &long, &long, &huge, "z"];
        let sizes = chunks(&lines).iter().map(|chunk| chunk.len()).collect::<Vec<_>>();
        assert_eq!(sizes, [2, 1, 1, 1]);
        assert!(chunks(&[]).is_empty());
    }

    #[test]
    fn reads_answers() {
        let answer = |text: &str, status: Value| {
            json!({ "responseData": { "translatedText": text }, "responseStatus": status })
        };
        let read = |answer: &Value, count| read(answer, count, FULL);
        assert_eq!(read(&answer("Kapı&#39;yı aç\nGir", json!(200)), 2).unwrap(), ["Kapı'yı aç", "Gir"]);
        assert!(read(&answer("tek satır", json!("200")), 2).unwrap().is_empty());
        assert_eq!(read(&answer("INVALID EMAIL PROVIDED", json!("403")), 1), Err(REFUSED.into()));
        let same = answer("PLEASE SELECT TWO DISTINCT LANGUAGES", json!("403"));
        assert_eq!(read(&same, 2).unwrap(), ["", ""]);
        assert_eq!(read(&answer("MYMEMORY WARNING: YOU USED ALL…", json!(200)), 1), Err(FULL.into()));
        assert!(read(&answer("", json!(200)), 1).is_err() && read(&Value::Null, 1).is_err());
    }

    /// Servis duruyor mu? Kendi cümlelerimizle.
    #[test]
    #[ignore = "internet ister"]
    fn really_translates() {
        let folder = std::env::temp_dir().join(format!("tini-ceviri-{}", std::process::id()));
        let lines = owned(&["The kettle sings in the morning", "♪", "Dejé la puerta abierta"]);
        let agent = crate::http_agent();
        // Adres servise gerçekten ulaşıyor mu? Bozuğunu geri çevirmesinden anlıyoruz.
        assert_eq!(ask(&agent, Some("gecersiz"), &["Blue kitchen"]), Err(REFUSED.into()));
        let first = translate(&agent, &folder, None, &lines).unwrap();
        println!("{first:?}");
        assert!(first.problem.is_none() && first.lines[1].is_empty() && !first.lines[0].is_empty());
        // İkincisi diskten gelmeli.
        let start = std::time::Instant::now();
        assert_eq!(translate(&agent, &folder, None, &lines).unwrap(), first);
        assert!(start.elapsed().as_millis() < 50);
        fs::remove_dir_all(folder).unwrap();
    }
}
