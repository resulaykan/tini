//! macOS'ta kurulum, uygulamayı Applications klasörüne sürüklemek; kendimiz bir şey yapmıyoruz.

pub const INSTALLED: &str = "--kuruldu";

pub fn hand_over(_args: &[String]) -> bool {
    false
}
