# Tını

Rust ile yazılmış, tarayıcı içermeyen kişisel YouTube Music istemcisi. Windows ve macOS için; ikisi de
aynı koddan derleniyor.

## Neler var?

- Ana sayfa, keşfet, kitaplık, geçmiş, sanatçı ve albüm sayfaları; hepsi kendi hesabının önerileriyle
- Çalma listeleri: ekleme, çıkarma, sürükleyerek sıralama, yeni liste, düzenleme, silme
- Kitaplığa ekleme, sanatçıya abone olma, beğenme; bunlar hesabında da değişir
- Şarkıya çift tık ya da solundaki oynat düğmesine tek tık başlatır, durdurur. Tek tık boştur.
- Sanatçı ve albüm adları her ekranda tıklanır, kendi sayfasını açar; alttaki çubukta şarkının adı
  oynatıcı sayfasını açar. YouTube'un sayfa vermediği adlar düz yazı kalır.
- Şarkının videosu: oynatıcı sayfasında kapağın üstündeki "Şarkı / Video" düğmesi ya da `V`. Ses kesilmez,
  görüntü ona uyar; yandaki düğme videoyu genişletir. Videosu olmayan şarkıda düğme kilitlidir.
- Şarkıyla birlikte akan sözler; bir satıra tıklayınca oradan çalar. YouTube'da zamanlısı yoksa LRCLIB'e
  bakılır. Yabancı sözleri istersen Türkçe gösterir, aslı altında kalır (sözlerin sağ altındaki düğme)
- Çalma sırası (sürükle, temizle, liste olarak kaydet), radyo ve havaları, otomatik çalma, tekrar
- Arama önerileri, karışık arama, podcast'ler, şarkı jeneriği, bağlantı kopyalama
- Arama kutusuna YouTube ya da YouTube Music bağlantısı yapıştırma: şarkı, liste, albüm, sanatçı
- Çaldıklarını YouTube geçmişine işler (Ayarlar > Oynatma'dan kapanır)
- Klavyenin medya tuşları; Windows'un ses göstergesinde, macOS'un "Şu An Çalan"ında şarkı bilgisi
- Sesin çıkacağı aygıtı seçme: Tını kulaklıktan, oyun hoparlörden (Ayarlar > Ses)
- Ses eşitleme, on bantlı ekolayzır ve şarkılar arası yumuşak geçiş (Ayarlar > Ses)
- Hız ve ton: hazır Slowed ve Nightcore ya da kendi ayarın; uyku zamanlayıcı (ikisi de
  hoparlörün solundaki düğmede)
- Müzikle uyanma: seçtiğin saatte seçtiğin şarkı kısık başlar, bir dakikada açılır (Ayarlar > Uyanma)
- Oynatıcı sayfasında müzikle oynayan çubuklar
- Dinleme istatistikleri: en çok dinlediğin şarkılar ve sanatçılar, günler, aylar, yıllar
- Sana özel karışıklar: bu ay en çok dinlediklerin, çoktandır açmadıkların ve benzerleri
- Şarkılar yavaşlar ya da açılmazsa bunu fark edip tek düğmeyle yt-dlp'yi güncelleme
- Kapatıp açınca sıra, şarkının saniyesi ve pencerenin yeri kaldığı gibi gelir
- Saatin yanındaki simgenin kendi menüsü: çalan şarkı, kapağı ve düğmeleri (macOS'ta menü çubuğunda)
- Pencere kapanınca saatin yanında çalışmaya devam etme, bilgisayarla birlikte başlama, çalan
  şarkıyı Discord'da gösterme (Ayarlar > Uygulama)
- Yeni sürümünü GitHub'dan kendisi çekip kurma (şimdilik yalnızca Windows)
- Koyu ve açık tema; "Otomatik" sistemin seçimini izler. Altı vurgu rengi
- İstersen donanım hızlandırma (Windows'ta Direct3D 11, macOS'ta Metal)

## Gerekenler

- Derlemek için: Rust; Windows'ta Visual Studio C++ derleme araçları, macOS'ta Xcode komut satırı
  araçları (`xcode-select --install`)
- Çalıştırmak için: 64 bit Windows 10 ya da 11, ya da Apple işlemcili bir Mac'te macOS 14 ve sonrası. Girişsiz dinlemeye başka bir şey gerekmez. Google ile
  giriş yapınca yt-dlp ve Node.js de gerekir; yoksa Tını kendisi kurar.

YouTube bir şey değiştirince 256 kbps şarkılar açılmayabilir ya da ~4 saniyede açılabilir; düzeltmesi
yt-dlp'nin yeni sürümüyle gelir. Tını bunu fark edince yenisi çıkmış mı diye bakar, çıkmışsa üstte "Güncelle"
düğmesi gösterir. Kendin bakmak için: Ayarlar > Uygulama > Şarkı bulucu.

### Başka bir bilgisayara göndermek

Windows için hazır dosya: <https://github.com/resulaykan/tini-indir/releases/latest/download/Tini.exe>

`powershell -ExecutionPolicy Bypass -File paketle.ps1` komutu `paket\Tini.exe` dosyasını üretir. O tek
dosya yeter, Visual C++ dosyaları içinde. İlk açılışta kendini `%LOCALAPPDATA%\Programs\Tini`
klasörüne kurar, masaüstüne kısayol koyar ve oradan devam eder; yönetici izni istemez. Orada eski bir
sürüm varsa üstüne yazar, açıksa kapatır. `cargo run` ile açılan kopya kendini kurmaz. Hesabın, ayarların ve dinleme geçmişin exe'de
değil `%LOCALAPPDATA%\Tini` klasöründe durduğu için onlar gitmez.

- Girişsiz dinleyen hiçbir şey indirmez, ilk şarkı hemen başlar. Google ile giriş yapılınca yt-dlp
  GitHub'dan, Node.js nodejs.org'dan iner (toplam ~65 MB) ve aynı klasöre açılır; bilgisayarda zaten
  varsa inmez. O sırada şarkılar 128 kbps çalar, bitince 256'ya geçer (Premium varsa).
- Girişsiz yol bir gün kapanırsa bu iki program o zaman iner; basılan şarkı bitince başlar.
- Dosya imzalı olmadığı için Windows ilk seferde "Kişisel bilgisayarınızı korudu" diyebilir: Ek bilgi >
  Yine de çalıştır.
- Google girişi WebView2 istiyor; Windows 11'de hep, güncel Windows 10'da çoğunlukla kuruludur.
- Kaldırmak için Tını'dan çıkıp `%LOCALAPPDATA%\Programs\Tini` ve `%LOCALAPPDATA%\Tini`
  klasörleriyle masaüstündeki kısayolu silmek yeter ("Windows açılınca başla" açıksa önce kapatılmalı).

### macOS'a kurmak

`./paketle-macos.sh` derler, `Tını.app` paketini hazırlar ve `/Applications` içine koyar; orada eskisi varsa
yerine geçer, açıksa kapatır. Ayarların ve dinleme geçmişin `~/Library/Application Support/Tini` içinde
durur. Aşağıda `%LOCALAPPDATA%\Tini` diye geçen her yer macOS'ta bu klasör.

### Yeni sürüm yayımlamak

`Cargo.toml` içindeki `version` satırını büyüt, sonra:
`powershell -ExecutionPolicy Bypass -File yayimla.ps1 -Not "Neler değişti"`. Betik paketi hazırlar ve
`tini-indir` deposuna koyar; herkesteki Tını oraya bakıyor.

Açık olan her Tını, başladıktan 20 saniye sonra ve 6 saatte bir oraya bakar. Yenisi varsa exe'nin
yanına indirir, GitHub'ın yazdığı SHA-256 özetiyle karşılaştırır, çalıştığını dener ve eskisinin
yerine koyar. Müzik kesilmez; üstte "Yeniden başlat" düğmesi çıkar, basılmazsa bir sonraki açılışta
yenisi başlar. Kendin bakmak için: Ayarlar > Hakkında. Kullandığın sürüm de orada yazıyor.

### Anında çalma için: yt-dlp klasörü

Ayarlar > Uygulama > Şarkı bulucu'daki düğme yt-dlp'nin GitHub sayfasındaki `yt-dlp_win.zip` paketini
`%LOCALAPPDATA%\Tini\yt-dlp\` içine kurar. 256 kbps'in hızlı yolu bu klasördeki çözücü betiğini
kullanıyor; klasör yoksa her şey yine çalışır ama 256 kbps şarkılar ~4 saniyede açılır.

Paket yalnızca yt-dlp'nin resmi adresinden iner, yayımlanan SHA-256 özetiyle karşılaştırılır ve
çalıştığı denenir. Bunlardan biri tutmazsa eski kopya olduğu gibi kalır.

## Şarkılar nasıl anında başlıyor?

1. **Adresi kendimiz soruyoruz (~0,3 sn).** yt-dlp her şarkıda YouTube'un sayfasını ve oynatıcı
   kodunu baştan işliyor (~4 sn). `resolver.rs` şarkı başına tek istek atıyor. 256 kbps'in adresi
   karıştırılmış geliyor; onu çözen programı `solver.rs` günde bir kez hazırlıyor.
   128 kbps için YouTube'un adresi karıştırmadan verdiği uygulama türüyle soruyoruz: giriş, yt-dlp ve
   Node istemiyor, adres ~0,1 saniyede geliyor (yt-dlp aynı işi ~10 saniyede bitiriyordu).
2. **Tıklamadan önce hazırlıyoruz.** Farenin üstünde durduğu şarkının, sıradakinin, listedeki
   ilk şarkının ve en üstteki arama sonucunun ilk ~10 saniyesi önceden iniyor. Tıklayınca ağ
   beklenmiyor.
3. **Bozulursa yavaşlıyor, durmuyor.** 256 kbps'in hızlı yolu reddedilirse sırayla girişli yt-dlp,
   kendi girişsiz isteğimiz ve girişsiz yt-dlp deneniyor, çözücü de arkada baştan hazırlanıyor.
4. **Premium yoksa boşuna denemiyor.** 256 kbps açılmayan hesapta doğrudan girişsiz yoldan
   başlanıyor (`app/route.rs`). YouTube girişsiz istekleri geri çevirmeye başlarsa Tını 10 dakika
   kendiliğinden istek atmıyor.
5. **Yarıda kesilirse sürdürüyor.** YouTube girişsiz adresle bazen şarkının yalnızca başını veriyor. O
   zaman aynı dosyanın yt-dlp'den gelen adresi bulunup (~6 sn) indirme kaldığı yerden sürüyor; dinleyen
   o sırada inmiş olan ~20 saniyeyi dinliyor.

## Sayfalar ve kapaklar

- Son açılan 8 sayfa beş dakika saklanıyor (`app/kept.rs`): geri dönünce ya da aynı yere yeniden
  girince internete sorulmuyor. Bulunduğun bölüme bir daha basmak sayfayı yeniler.
- İnen kapaklar `%LOCALAPPDATA%\Tini\kapaklar` klasöründe de duruyor (`stash.rs`), en çok 48 MB; en
  uzun süredir görülmeyenler silinir. Uygulama yeniden açılınca kapaklar oradan gelir. "Çıkış yap" klasörü
  boşaltır.

## Şarkının videosu

- Klip yalnızca istenince aranıyor: önce YouTube'un o şarkıya bağladığı klip, yoksa videolarda aynı ad ve
  sanatçı (`video.rs`).
- Ses hep Tını'nın kendi oynatıcısından çalıyor; ekolayzır, hız ve ses eşitleme videoda da işliyor.
  Görüntüyü sistemin oynatıcısı sessizce ekran kartında çözüyor ve sesin saatine uyuyor.
- Windows'ta klip, pencerenin içinde ayrı küçük bir pencerede. Üstüne açılan menülerin yerinde o
  pencereye delik açılıyor (`video/windows.rs`), yoksa menüler altında kalırdı.
- Sayfadan çıkınca klip durur, 20 saniye sonra da kapanıp belleğini bırakır. Açıkken Görev Yöneticisi'nde
  ~25 MB fazla görünür.

## İki sistem, tek kod

Uygulamanın neredeyse tamamı ortak. Sisteme göre değişen işlerin her birinin ortak bir yüzü ve altında iki
dosyası var: örneğin `tray.rs` ve `tray/windows.rs`, `tray/macos.rs`. Yeni bir özellik ortak dosyalara
yazılınca ikisine birden geliyor; yalnızca sistemle konuşan kısım iki kez yazılıyor.

Her gönderimde GitHub kodu hem Windows'ta hem macOS'ta derleyip sınıyor
(`.github/workflows/denetim.yml`); biri ötekini bozarsa orada görünür.

## Kullanım

- `cargo run --release` ya da doğrudan bir aramayla: `cargo run --release -- daft punk`
- Testler: `cargo test`. İnternet, ses aygıtı ve Premium girişi isteyenler: `cargo test -- --ignored`
- `ui/tests.rs` ekranları pencere açmadan resme döker; `TINI_RESIM` klasörünü göstermen gerekir
- Kısayollar: Boşluk oynat/duraklat, Ctrl+← ve Ctrl+→ önceki/sonraki, Ctrl+F arama, Esc ya da farenin yan
  tuşu geri
- Sitedeki harfler de çalışır: `J` sonraki, `K` önceki, `H` ve `L` 10 saniye geri/ileri, `M` sesi kapat,
  `S` karıştır, `R` tekrar, `Q` oynatıcı sayfası, `V` video, `/` arama

## Ayarlar

Sağ üstteki çarktan açılır, `%LOCALAPPDATA%\Tini\ayarlar.json` içinde durur. Dosyayı silersen
varsayılanlara döner.

**Donanım hızlandırma** kapalı gelir, çünkü uygulamanın derdi az bellek. Açınca arayüzü ekran kartı
çizer: 1920×1040 pencerede kaydırırken kare başına işlemcinin işi ~12 ms'den ~0,5 ms'ye iniyor,
bellek ~10 MB artıyor (RX 570 ile ölçüldü). Ekran kartı kullanılamazsa kendiliğinden işlemciye döner.

**Kapatınca arka planda çalış** açık gelir: kapatma düğmesi pencereyi saklar, müzik sürer. Simgeye
tıklayınca pencere döner, sağ tık menüsündeki "Çık" uygulamayı kapatır. Tını açıkken bir daha
çalıştırırsan yenisi açılmaz, eskisi öne gelir.

**Windows açılınca başla** kapalı gelir. Açınca bilgisayarla birlikte saatin yanında başlar; pencere
de müzik de açılmaz. Kayıt defterindeki `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` altına
"Tini" satırını yazar, kapatınca siler. Programı başka klasöre taşırsan bir kez elle aç, satır yeni
yerine döner.

**Ses eşitleme** açık gelir: her şarkı aynı ses düzeyine (−14 LUFS) getirilir. YouTube şarkının
düzeyini söylüyorsa o kullanılır, söylemiyorsa Tını çalarken ölçüp yavaş yavaş ayarlar. Yüksek
şarkılar kısıldığı için genel ses biraz azalmış gelebilir; ses düzeyini bir kez açman yeter.

**Hız ve ton** Normal'e dönene kadar bütün şarkılara uygulanır; oynatıcı çubuğundaki küçük rozet
(örneğin 0,85×) bunu hatırlatır.

**Dinleme istatistikleri** açık gelir ve bu bilgisayardan çıkmaz: `%LOCALAPPDATA%\Tini\dinlenenler.jsonl`.
En az yarım dakika dinlenen şarkı sayılır. YouTube geçmişinden bağımsızdır; İstatistik sayfasının
altından silinir.

**Yumuşak geçiş** kapalı gelir. Şarkı kendi kendine bitince çalışır; sen başka şarkıya basınca
beklemeden ona geçilir. "Tek şarkıyı tekrarla" açıkken geçiş yapılmaz.

**Kaldığın yer** ayrı bir ayar değil. Sıra `sira.json`, şarkının saniyesi ve pencerenin yeri
`kalinan_yer.json` içinde; çalarken beş saniyede bir yazılır, bilgisayar birden kapansa da kaybolmaz.
Açılınca şarkı durur hâlde bekler.

**Ses çıkışı** Windows'un seçtiği aygıtı izler; istersen birini sabitlersin. O aygıt çıkarılırsa müzik
Windows'un seçtiğinden sürer, takılınca geri döner.

**Yüksek (256 kbps)** yalnızca Premium hesapta açılır, değilse kilitli durur. YouTube her şarkıyı 256
kbps vermiyor: kullanıcıların yüklediği remiks ve videolar Premium'da da 128 kbps gelir. Çubuktaki
yazı o an gerçekten çalanı gösterir.

**Müzikle uyan** kapalı gelir. Gün seçersen her hafta o günlerde, seçmezsen bir kez çalar. Bilgisayar
ve Tını açık kalmalı; pencereyi kapatırsan saatin yanında bekler. Son 12 saatte bilgisayarın
kendiliğinden uyumasını engeller (sen uyutursan ya da kapatırsan çalamaz). O sırada zaten müzik
çalıyorsa kesilmez, yalnızca "Günaydın" penceresi çıkar. Müzik 25 saniyede başlamazsa Windows'un
alarm sesi devreye girer.

**Söz çevirisi** kapalı gelir, çünkü sözleri dışarı gönderir: MyMemory adlı ücretsiz servise yalnızca
satırlar gider, şarkının adı ve hesabın gitmez. Üyeliksiz günde 5000 harf hakkı var, bu da birkaç yeni
şarkı demek. Ayarlar > Oynatma'daki kutuya e-posta adresini yazarsan hak günde 50.000 harfe çıkar; o
zaman adresin de her istekte MyMemory'ye gider. Çevrilenler `%LOCALAPPDATA%\Tini\ceviriler` içinde
saklanır, ikinci kez sorulmaz.

**Zamanlı sözler** önce YouTube'dan isteniyor. Orada yoksa şarkının adı, sanatçısı, albümü ve süresi LRCLIB
adlı açık söz arşivine soruluyor; hesabın ve kim olduğun gitmiyor.

**Sana özel karışıklar** dinleme istatistiklerinden bilgisayarında hesaplanır. Bir karışık en az beş
şarkı bulunca belirir, dinledikçe çoğalır.

**Discord'da göster** kapalı gelir, açmak yeter; Tını'nın Discord'daki kimliği programın içinde
(`discord.rs`). Tını şarkının adını, sanatçısını, kapağının adresini ve YouTube
Music bağlantısını bilgisayarındaki Discord uygulamasına verir; Discord bunları profilini
görebilenlere gösterir. Duraklatınca profilden kalkar.

## Neden az bellek kullanıyor?

- Donanım hızlandırma kapalıyken ekran kartı sürücüsü hiç yüklenmiyor: arayüzü `raster.rs`
  işlemciyle çiziyor, o da yalnızca değişen yerleri.
- Çalan şarkı RAM'de değil, kapanınca silinen geçici bir dosyada duruyor.
- Yazı tipleri belleğe okunmuyor, Windows'un ortak kopyası kullanılıyor.
- Kapaklar tam ekrandaki boylarında saklanıyor, bellekte en çok 10 MB; gerisi diskten geliyor.
- Pencere saatin yanına saklanınca resmi de bellekten siliniyor.

Yeni bir şarkının adresi aranırken yarım saniyeliğine ayrı bir Node süreci (yedek yolda birkaç
saniyeliğine yt-dlp) açılır; onların belleği buna dahil değil.

## Google girişi

- Şifre, ayrı bir WebView2 penceresinde doğrudan Google'ın sayfasına yazılır; uygulama görmez.
- YouTube çerezleri `%LOCALAPPDATA%\Tini\oturum.bin` içinde DPAPI ile şifreli durur, dosyayı
  yalnızca aynı Windows kullanıcısı açabilir.
- YouTube bu çerezleri kısa süreli veriyor. Süre dolunca aynı WebView2 penceresi görünmeden birkaç
  saniyeliğine açılıp yenisini alıyor; o sırada ~200 MB bellek kullanan ayrı süreçler görürsün.
  Bunun için pencerenin profili `%LOCALAPPDATA%\Tini\giris` klasöründe kalıyor. İçinde Google
  oturumunun çerezleri var; WebView2 onları Windows hesabınla şifreliyor.
- Hızlı yol çerezleri diske yazmaz. Yedek yolda yt-dlp onları düz dosyadan okuyabildiği için
  aynı klasörde birkaç saniyeliğine şifresiz bir kopya oluşur ve iş bitince silinir.
- YouTube'un oynatıcı kodu Node'un `--permission` kipinde çalışır: ağa ve diske erişemez,
  çerezleri görmez.
- Zamanlı sözler telefon uygulamasının adresinden, girişsiz soruluyor; hesabınla ilişkilenmiyor.
- "Çıkış yap" bu bilgisayardaki oturumu ve o profili siler. Google tarafında da kapatmak için:
  Google Hesabı > Güvenlik > Cihazlarınız.

## Simgeler

Bütün simgeler `icons/` klasöründe, 20×20'lik bir kareye çizilmiş SVG dosyaları; derlerken programın
içine giriyorlar. Birini değiştirmek için dosyasını düzenleyip yeniden derlemen yeter (tarayıcıda
açıp bakabilirsin). Yeni bir tane için dosyayı klasöre koy, adını `src/icons.rs` içindeki listeye
ekle. `path`, `circle` ve `rect` okunuyor; yollarda `M L H V C A Z` komutları var.

## Kod nerede ne yapıyor?

| Dosya | Görevi | Öğreteceği konu |
|---|---|---|
| `api.rs` | YouTube Music'e giden bütün istekler | `Result`, `?`, serileştirme |
| `parse.rs` | Gelen JSON'u okuma | `Option`, özyineleme, yineleyiciler |
| `lyrics.rs` | Zamanlı şarkı sözleri | İkili arama (`partition_point`) |
| `translate.rs` | Sözlerin Türkçesi | Dış bir servisi sınırlarıyla kullanma, önbellek |
| `links.rs` | Yapıştırılan bağlantıyı okuma | Yazı dilimleri, `split_once`, `match` |
| `resolver.rs` | Ses adresini bulma: doğrudan, olmazsa yt-dlp ile | Yedekli tasarım, hata yönetimi |
| `solver.rs` | YouTube'un karıştırdığı adresi çözen küçük Node programı | Süreçlerle konuşma, `static` + `Mutex` |
| `repair.rs` | yt-dlp ile Node'u kurma, yt-dlp'yi güncelleme | Özet doğrulama, yarıda kalsa da bozulmayan kurulum |
| `update.rs` | Tını'nın yeni sürümünü kurma | Çalışan bir exe'yi değiştirme |
| `install.rs` | İndirilen dosyanın kendini kurması, masaüstü kısayolu (Windows) | COM arayüzleri |
| `mark.rs`, `build.rs` | Tını'nın simgesi, exe'nin içine de girer; macOS köprüsünü derleme | Derleme betiği, ikili dosya biçimi |
| `login.rs` | Giriş penceresi, oturumu yenileme | Ayrı süreç, `Arc` + `Mutex` ile paylaşma |
| `brave.rs` | Brave'deki oturumla giriş (yalnızca macOS) | Dosya biçimi okuma, şifre çözme |
| `media.rs` | Klavyenin medya tuşları | WinRT, geri çağırma (callback) |
| `video.rs` | Şarkının klibini bulma | Yedekli arama, HLS listeleri |
| `video/windows.rs`, `video/macos.rs` | Klibi gösterip sese uydurma | Olaylar, kapatma sırası, `Drop` |
| `tray.rs` | Saatin yanındaki simge, uygulamanın tek kopya çalışması | Win32 penceresi, `thread_local` |
| `flyout.rs` | O simgenin menüsü: yuvarlak köşeli, gölgeli küçük pencere | Saydam pencere, `Drop` ile geri verme |
| `discord.rs` | Discord uygulamasıyla konuşma | Named pipe, ikili mesaj biçimi |
| `session.rs` | Çerezleri şifreleme, istek imzalama | `unsafe` ve güvenli sarmalama, `Drop` |
| `stream.rs` | İndirirken okunabilen geçici dosya, sunucu yarışı | `Mutex`, `Condvar`, `Read`/`Seek` trait'leri |
| `player.rs` | Çözme, yumuşak geçiş, kilitsiz halka tampon, ses çıkışı | Atomikler, `Ordering`, kanallar |
| `equalizer.rs` | Ekolayzır süzgeçleri | Sayısal ses işleme, diziler, `f64` |
| `loudness.rs` | Şarkının ses düzeyini ölçme ve eşitleme | Uluslararası bir ölçüyü (BS.1770) koda dökme |
| `limiter.rs` | Yükseltilen sesin patlamasını önleme | Halka tampon, ileriye bakma |
| `tempo.rs` | Hız ve ton değiştirme | Dalgaları kesip üst üste ekleme (WSOLA) |
| `spectrum.rs` | Görselleştiricinin çubukları | Hızlı Fourier dönüşümü |
| `app.rs` | Durum ve kurallar | `enum` ile mesajlaşma |
| `app/clip.rs` | Klibi açma, kapatma, gizleme | Ne zaman bırakılacağını bilmek |
| `app/library.rs` | Hesapta değişiklik yapan işler | Önce göster, olmazsa geri al |
| `app/listening.rs` | Kaldığın yer, dinleme sayacı, uyku zamanlayıcı | Zamanla ilgili durum, `Instant` |
| `app/waking.rs` | Alarm çalınca olanlar | Yedek plan, sesi yavaşça açma |
| `app/route.rs` | Adresi aramaya hangi yoldan başlanacağı | Bir kez öğrenip hatırlamak |
| `app/renewing.rs` | Yeni sürümü arkada kurma, yeniden başlatma önerisi | Uzun işi arayüzü durdurmadan yürütme |
| `app/mending.rs` | Eksikleri kurma, şarkıların yavaşladığını fark etme | Belirtiden sonuç çıkarma |
| `alarm.rs` | Alarmın sıradaki vakti, bilgisayarı uyanık tutma | Takvim hesabı |
| `memory.rs` | Sıranın ve pencerenin hatırlanması | Yarım kalmayan dosya yazma |
| `stats.rs` | Dinleme günlüğü ve özetleri | `HashMap`, gruplama, takvim hesabı |
| `mixes.rs` | Sana özel karışıklar | Sıralama, süzme, puanlama |
| `autostart.rs` | Bilgisayarla birlikte başlama | Kayıt defteri, LaunchAgent |
| `feed.rs` | Raflı sayfaların (ana sayfa, sanatçı…) ayrıştırılması | `enum` ile veri modelleme |
| `settings.rs` | Ayar dosyası | `Default`, bozuk veriye dayanıklılık |
| `theme.rs` | Koyu ve açık renkler | `thread_local`, `Cell` |
| `ui/` | Çizim (egui): iskelet, sayfalar, oynatıcı, akan sözler, pencereler | Ödünç alma kuralları, closure'lar, makro |
| `covers.rs` | Kapakları indirme, boyutlama, renk seçme | İş kuyruğu, thread havuzu |
| `shell.rs` | Pencere ve olay döngüsü | Trait'ler, generic'ler, olay döngüsü |
| `raster.rs` | Üçgenleri piksele çevirme | Dilimler, sabit hesaplar, performans |
| `gpu.rs` | Aynı üçgenleri Direct3D 11 ya da Metal ile çizme | COM, `unsafe`, gölgelendirici |
| `strips.rs`, `pages.rs` | macOS'ta pencereye yazma ve belleği geri verme | Ortak bellek, kendi ayırıcını yazma |
| `macos/` | macOS ile konuşan Objective-C köprüsü | Rust'tan C işlevi çağırma |
| `fonts.rs` | Sistemin yazı tipleri | Bellek eşleme, `unsafe` |
| `icons.rs` | `icons/` klasöründeki SVG simgeleri okuyup piksele çevirme | Metin ayrıştırma, `include_str!`, uzaklıkla çizim |

Okumaya `app.rs` ile başla, sonra `api.rs`; `player.rs` en zoru, sona bırak.
