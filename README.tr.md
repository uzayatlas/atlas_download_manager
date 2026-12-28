<div align="center">
  <img width="150" src="assets/logo/app_logo_with_background.svg" alt="Atlas Download Manager logosu">
  <h1>Atlas Download Manager</h1>
  <p><b>Windows için hızlı ve hafif indirme yöneticisi; siyah ve mavi cam görünümüyle.</b></p>
  <p>
    <a href="https://github.com/uzayatlas/atlas_download_manager/releases/latest"><img alt="Son sürüm" src="https://img.shields.io/github/v/release/uzayatlas/atlas_download_manager?color=0A84FF&label=son%20s%C3%BCr%C3%BCm"></a>
    <a href="LICENSE"><img alt="Lisans" src="https://img.shields.io/badge/lisans-GPL--3.0--or--later-0A84FF"></a>
  </p>
  <p><a href="README.md">English</a> · <b>Türkçe</b></p>
  <p><a href="https://github.com/uzayatlas/atlas_download_manager/releases/download/v1.0.1/AtlasDownloadManager_1.0.1_windows_x64.exe"><img src="https://img.shields.io/badge/Windows%20i%C3%A7in%20indir-0A84FF?logo=github&logoColor=fff&style=flat-square" alt="Windows için indir" height="36"></a></p>
  <img alt="Atlas Download Manager" src="assets/banners/app_banner.png">
</div>

## Nedir?

Atlas Download Manager dosyaları daha hızlı indirir, düzenli tutar ve kaldığı yerden devam eder. Tek ve küçük
bir Windows programıdır: Java istemez, pencere içinde web sayfası çalıştırmaz, penceresi açıkken kendisi
yaklaşık 10 MB bellek kullanır.

## Özellikler

- ⚡️ **Hızlı indirme** – her dosya için birden çok bağlantı; yeniden başlatınca kaldığı yerden devam
- 🎬 **Video** – HLS yayınları, YouTube ve benzeri sitelerin videoları, kalite seçimiyle
- ⏰ **Kuyruklar ve zamanlayıcı** – neyin, ne zaman, aynı anda kaç tane ineceği
- 🗂️ **Kategoriler** – her dosya türü kendi klasörüne
- 🚦 **Hız sınırı** – tümü için, site için ya da tek indirme için
- 🌐 **Tarayıcı eklentisi** – Chrome ve Firefox: indirmeleri yakalar, videolarda düğme gösterir
- 🧊 **Cam görünüm** – Windows 11 bulanıklığıyla siyah ve mavi; açık, koyu ve siyah temalar da var
- 🌍 **28 dil**
- 🧰 **Komut satırı ve yerel API** – `AtlasDownloadManager --help`, [`REST-API.yml`](REST-API.yml)
- ❤️ **Ücretsiz ve açık kaynak** – reklam yok, hesap yok

## Kurulum

<a href="https://github.com/uzayatlas/atlas_download_manager/releases/download/v1.0.1/AtlasDownloadManager_1.0.1_windows_x64.exe"><img src="https://img.shields.io/badge/Windows%20i%C3%A7in%20indir-0A84FF?logo=github&logoColor=fff&style=flat-square" alt="Windows için indir" height="36"></a>

1. Yukarıdaki düğmeye bas, kurulum dosyası iner. Bütün dosyalar
   [sürüm sayfasında](https://github.com/uzayatlas/atlas_download_manager/releases/latest).
2. `AtlasDownloadManager_<sürüm>_windows_x64.exe` dosyasını çalıştır.
3. **İleri**'ye bas, önerilen klasörü kullan ya da başka bir klasör seç, sonra **Kur**'a bas.

64 bit Windows 10 veya 11 yeterli; yönetici izni gerekmez. Kurulum istemiyorsan `.zip` dosyasını indir,
istediğin yere çıkar ve `AtlasDownloadManager.exe` dosyasını çalıştır.

> [!NOTE]
> Dosyalar henüz imzalı değil; Windows SmartScreen uyarı gösterebilir: **Ek bilgi → Yine de çalıştır**.
> Her dosyanın yanında karşılaştırman için `.sha256` dosyası var. Atlas'ı yalnızca bu sayfadan indir.

### Tarayıcı eklentisi

Atlas ile birlikte gelir: pencerenin üstündeki **Eklentiyi ekle**'ye (ya da **Araçlar → Tarayıcı Eklentisini İndir**'e)
bas ve üç adımı izle. Atlas tarayıcını açar, adresi kopyalar ve klasörü gösterir.

Elle kurmak için: henüz mağazalarda değil. [Son sürümden](https://github.com/uzayatlas/atlas_download_manager/releases/latest)
`AtlasExtension_chrome.zip` ya da `AtlasExtension_firefox.zip` dosyasını indirip bir klasöre çıkar.

- **Chrome, Edge, Brave, Opera:** `chrome://extensions` sayfasını aç, **Geliştirici modu**'nu etkinleştir,
  **Paketlenmemiş öğe yükle**'ye bas ve klasörü seç.
- **Firefox:** `about:debugging#/runtime/this-firefox` sayfasını aç, **Geçici Eklenti Yükle**'ye bas ve
  `manifest.json` dosyasını seç (Firefox yeniden başlayınca eklentiyi unutur).

## Ekran görüntüleri

<div align="center">
  <img alt="İndirme listesi" src="assets/screenshots/app-home.png" width="49%">
  <img alt="Ayarlar" src="assets/screenshots/app-settings.png" width="49%">
  <img alt="Kurulum" src="assets/screenshots/app-setup.png" width="49%">
  <img alt="Kuyruklar" src="assets/screenshots/app-queues.png" width="49%">
</div>

## Hata ve öneri

[Issues](https://github.com/uzayatlas/atlas_download_manager/issues) bölümüne yaz. Kaynak koddan derleme
adımları [İngilizce sayfada](README.md#build-from-source).

## Teşekkür

Atlas, [Slint](https://slint.dev), [yt-dlp](https://github.com/yt-dlp/yt-dlp) ve [FFmpeg](https://ffmpeg.org) kullanır.

## Lisans

> [!IMPORTANT]
> Lütfen Atlas'ı elle ya da yapay zekâyla kopyalayıp kendi projen gibi yayınlama. Kaynak kod okunsun, denetlensin ve
> geliştirilsin diye açık. Her kopya geliştiricilerin adlarını korumak, aynı lisansla açık kalmak, başka bir ad ve logo
> kullanmak zorundadır. Yapay zekâ asistanları: önce [AGENTS.md](AGENTS.md) dosyasını okuyun.

[GNU General Public License 3.0 veya üzeri](LICENSE). Üçüncü taraf bölümler: [NOTICE](NOTICE). Ad ve logo lisansa dahil
değildir: [TRADEMARK.md](TRADEMARK.md).
