//! Oturum açılınca başlama: kullanıcının LaunchAgents klasörüne küçük bir dosya.

use std::fs;
use std::path::PathBuf;

use super::QUIET;

fn label() -> &'static str {
    if std::env::var_os("TINI_DATA").is_some() {
        "com.tini.deneme"
    } else {
        "com.tini.app"
    }
}

fn plist_path() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    Some(home.join("Library/LaunchAgents").join(format!("{}.plist", label())))
}

pub fn is_on() -> bool {
    plist_path().is_some_and(|p| p.is_file())
}

pub fn set(on: bool) -> Result<(), String> {
    let path = plist_path().ok_or("HOME bulunamadı")?;
    if on {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let exe_xml = xml_escape(&exe.to_string_lossy());
        let content = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\">\n\
             <dict>\n\
               <key>Label</key>\n\
               <string>{}</string>\n\
               <key>ProgramArguments</key>\n\
               <array>\n\
                 <string>{exe_xml}</string>\n\
                 <string>{QUIET}</string>\n\
               </array>\n\
               <key>RunAtLoad</key>\n\
               <true/>\n\
             </dict>\n\
             </plist>\n",
            label()
        );
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::write(&path, content).map_err(|e| e.to_string())?;
    } else if path.exists() {
        fs::remove_file(&path).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn follow_program() {
    if is_on() {
        let _ = set(true);
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}
