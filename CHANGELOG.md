# Changelog

Release notes for Colab Dashboard, newest first. Each entry is written in English and then in
Turkish (Türkçe). Older releases are described on the
[GitHub Releases](https://github.com/mbilalbenli/colab-dashboard/releases) page.

## v0.7.1 (2026-12-18)

### English

- **Machines** now lists open Colab machines from every connected account in one view.
  The account filter shows the total active machine count or narrows the list to one
  account, with per-account machine counts and account badges on each card.
- **Non-active accounts** are read-only in the machine list: their machines stay
  visible, but stopping is disabled in the UI and rejected by the backend. Switch
  accounts to stop them.
- **Account switching** immediately refreshes the machine list, stop permissions and
  credit history. Stale machines or history from the previous account are no longer
  shown as active.
- **Live load** samples every account's machines with that account's own credentials.
  The dashboard deploy picker and tray details show only the active account's machines.
  A listing error on one account no longer hides other accounts' machines.

### Türkçe

- **Makineler** artık bağlı her hesabın açık Colab makinelerini tek görünümde listeliyor.
  Hesap filtresi toplam aktif makine sayısını gösteriyor ya da listeyi tek bir hesaba
  daraltıyor; hesap başına makine sayıları ve kartlarda hesap etiketleri bulunuyor.
- **Aktif olmayan hesaplar** makine listesinde salt okunur: makineler görünmeye devam
  ediyor ancak durdurma arayüzde kapatılıyor ve backend tarafından da reddediliyor.
  Durdurmak için o hesaba geçin.
- **Hesap değiştirmek** makine listesini, durdurma yetkilerini ve kredi geçmişini hemen
  yeniliyor. Önceki hesabın eski makineleri veya geçmişi artık aktif hesap gibi
  gösterilmiyor.
- **Canlı yük** her hesabın makinelerini kendi kimlik bilgileriyle örnekliyor. Kontrol
  Paneli makine seçici ve tepsi ayrıntıları yalnız aktif hesabın makinelerini gösteriyor.
  Bir hesaptaki listeleme hatası diğer hesapların makinelerini artık gizlemiyor.

## v0.7.0 (2026-12-17)

### English

- **Quick Launch** shows **Drive configured** for a saved login while the VM connection
  is pending. **Drive Ready** requires caching to be on and the mount to be verified (#9).
- **Drive setup** explains when a new runtime needs Google approval, how Colab confirms
  it automatically and when to confirm manually after granting access (#13).
- **Initial setup** preserves edits to the Drive cache path during refreshes, even
  when you clear the field. Submitting a blank field uses the configured path.
- **System tray** returns focus to **Stop** immediately after Cancel or Escape so you
  can reopen the prompt and confirm with Enter (#10).
- **Builds and tests** package translations separately so browsers can cache them
  across app changes. The Unix launcher test respects the caller’s `umask` (#12, #11).
- **Contributor docs** link project goals and acceptance criteria, refresh the README
  screenshots and explain how to start Vite alongside Tauri (#8, #16).
- **Releases** require a version tag to publish. Branches still support dry runs (#17).

### Türkçe

- **Tek Tıkla Başlat & Çalıştır** bölümünde oturum kayıtlıysa ve sanal makine bağlantısı
  bekleniyorsa **Drive yapılandırıldı** yazıyor. **Drive Hazır** yalnızca önbellek
  açıkken ve bağlantı doğrulandığında görünüyor (#9).
- **Drive kurulum kılavuzu** yeni bir sanal makinenin ne zaman Google izni isteyebileceğini,
  Colab’ın izni nasıl doğruladığını ve izin verdikten sonra hangi durumlarda elle
  onay vermeniz gerektiğini açıklıyor (#13).
- **İlk kurulumda** ayarlar yenilendiğinde Drive önbellek yolunda yaptığınız değişiklikler
  korunuyor. Alanı temizlerseniz boş kalıyor. Boş gönderirseniz kayıtlı yol kullanılıyor.
- **Sistem tepsisinde** Vazgeç’e veya Escape tuşuna bastığınızda odak hemen **Durdur**
  düğmesine dönüyor. Onay penceresini tekrar açıp Enter ile onaylayabilirsiniz (#10).
- **Derleme ve testler** kapsamında çeviriler ayrı bir pakete taşındı. Böylece uygulama
  değiştiğinde tarayıcı önbellekteki çevirileri kullanabiliyor. Unix başlatıcısının
  testi artık kullanıcının `umask` ayarını dikkate alıyor (#12, #11).
- **Katkıda bulunanlar için** proje hedeflerine ve kabul ölçütlerine bağlantılar eklendi.
  README’deki ekran görüntüleri yenilendi ve Vite ile Tauri’nin birlikte nasıl
  başlatılacağı açıklandı (#8, #16).
- **Sürüm yayımlamak** için sürüm etiketi gerekiyor. Dallarda yayımlama yapmadan
  deneme derlemesi çalıştırabilirsiniz (#17).

## v0.6.0 (2026-12-16)

### English

- **Google Drive** now uses the Drive API directly on the desktop. After upgrading,
  reconnect under **Settings → Model access → Google Drive** and grant access in
  the browser. You can cancel the wait and retry. The cache switch, desktop login
  and Colab mount each have their own status.
- **Drive Cache** shows account storage, model sizes, file paths and modification
  times without starting a VM. Search and filter cached models, check their files
  against the saved manifest and move a verified copy to Trash after stopping services.
- **Models** skips unrelated helper scripts when downloading custom Hugging Face
  models. Models requiring remote code remain blocked. The wizard shows the declared
  architecture and stops before saving if no supported single GPU has enough memory.
- **Blender** uses Colab's native Drive mount. A local sync can leave the upload
  unverified. Check Drive before stopping the VM.
- **System tray** asks for confirmation before stopping all VMs or quitting the app.
- **SSH tunnels** check the target session before connecting to avoid accidentally
  starting a billable CPU VM (#14, thanks to @berkay-aydnn).
- **MCP** handles concurrent requests over stdio. Image generation supports negative
  prompts and up to four reference images, including local files through MCP
  (#15, thanks to @berkay-aydnn).
- **Bilge** model entries and the README flag public demo and “Built with Bilge”
  attribution terms to review before publishing.
- **Model catalog** ships with 25 entries. If your previous selection is missing
  after upgrading, choose another model for that service. When running from source,
  you can add entries to the optional [local catalog](https://github.com/mbilalbenli/colab-dashboard/blob/v0.6.0/README.md#local-catalog).
  These entries stay on your machine and are excluded from the binary.

### Türkçe

- **Google Drive** masaüstünde doğrudan Drive API’sini kullanıyor. Güncellemeden
  sonra **Ayarlar → Model erişimi → Google Drive** bölümünden yeniden bağlanıp
  tarayıcıda izin verin. Beklemeyi iptal edip tekrar deneyebilirsiniz. Önbelleğin,
  masaüstü oturumunun ve Colab bağlantısının durumları ayrı gösteriliyor.
- **Drive Önbelleği** sayfasında sanal makine başlatmadan depolama kullanımını,
  model boyutlarını, dosya yollarını ve değişiklik tarihlerini görebilirsiniz.
  Modelleri arayıp filtreleyebilir, dosyaları kayıtlı listeyle karşılaştırabilir
  ve servisleri durdurduktan sonra doğrulanmış kopyayı çöp kutusuna taşıyabilirsiniz.
- **Modeller** sihirbazı Hugging Face’ten model indirirken gereksiz yardımcı
  betikleri atlıyor. Uzak kod gerektiren modeller engellenmeye devam ediyor.
  Sihirbaz, modelin bildirdiği mimariyi gösteriyor ve desteklenen GPU’ların
  hiçbiri tek başına yeterli belleğe sahip değilse kaydetmeyi engelliyor.
- **Blender** Colab’ın yerleşik Drive bağlantısını kullanıyor. Yerel eşitlemeden
  sonra yükleme henüz doğrulanmamış olabilir. Sanal makineyi durdurmadan önce
  dosyanın Drive’a ulaştığını kontrol edin.
- **Sistem tepsisi** tüm sanal makineleri durdurmadan veya uygulamadan çıkmadan
  önce onay istiyor.
- **SSH tünelleri** yanlışlıkla ücretli bir CPU makinesi başlatmamak için bağlantı
  öncesinde hedef oturumu kontrol ediyor (#14, katkısı için @berkay-aydnn’a teşekkürler).
- **MCP** artık stdio üzerinden eşzamanlı istekleri işliyor. Görsel üretiminde
  negatif istem ve en fazla dört referans görseli kullanabilirsiniz. MCP üzerinden
  yerel dosyalar da seçebilirsiniz (#15, katkısı için @berkay-aydnn’a teşekkürler).
- **Bilge** modellerinin açıklamalarında ve README’de, herkese açık bir demo
  yayımlamadan önce lisans koşullarını ve “Built with Bilge” ibaresine ilişkin
  kuralları incelemeniz hatırlatılıyor.
- **Model kataloğu** 25 seçenek sunuyor. Güncellemeden sonra önceki seçiminiz
  listede yoksa ilgili servis için başka bir model seçin. Uygulamayı kaynak koddan
  çalıştırıyorsanız isteğe bağlı [yerel kataloğa](https://github.com/mbilalbenli/colab-dashboard/blob/v0.6.0/README.md#local-catalog) model
  ekleyebilirsiniz. Bu kayıtlar bilgisayarınızda kalır ve uygulamaya gömülmez.

## v0.5.1 (2026-12-15)

### English

- **Models** brings the full catalog into one list per service. Search by name or path,
  filter by Hugging Face or Google Drive, and add a model from the current view.
  The wizard checks supported file formats before saving. It accepts Transformers and
  Diffusers safetensors, VITS safetensors and Piper ONNX voices.
- **Text to Speech** starts with language selection. Find dedicated checkpoints such as
  F5-TTS Turkish, language-specific MMS and Piper voices, and multilingual engines in the
  same view. Changing language never starts a VM or silently switches models. If the
  selected model is incompatible, pick a matching one before generating audio.
- **New speech options** include Kokoro-82M, Qwen3-TTS 1.7B CustomVoice and F5-TTS v1 Base.
- **Linux** uses a native player when missing GStreamer plugins could crash the speech
  preview. Downloads remain available without a player. The source launcher now shows
  startup and build progress and focuses an existing up-to-date window.

### Türkçe

- **Modeller** sayfasında her servisin tek bir listesi var. Ada veya konuma göre arayın,
  Hugging Face ya da Google Drive ile filtreleyin ve aynı ekrandan model ekleyin.
  Sihirbaz kaydetmeden önce dosya biçimini denetler. Transformers, Diffusers ve VITS
  için safetensors, Piper için ONNX desteklenir.
- **Seslendirme** ekranında önce dili seçin. F5-TTS Turkish gibi tek dil için eğitilmiş
  modelleri, MMS ve Piper’ın o dile ait seçeneklerini ve çok dilli modelleri birlikte görün.
  Dili değiştirmek sanal makine başlatmaz veya modeli kendiliğinden değiştirmez.
  Mevcut model uyumsuzsa ses üretmeden önce uygun bir model seçin.
- **Ses kataloğuna** Kokoro-82M, Qwen3-TTS 1.7B CustomVoice ve F5-TTS v1 Base eklendi.
- **Linux’ta** eksik GStreamer eklentilerinin ses önizlemesini çökertmesini önlemek için
  sistem oynatıcısı kullanılır. Oynatıcı yoksa dosyayı indirebilirsiniz. Kaynak koddan
  başlatırken açılış ve derleme ilerlemesi gösterilir. Güncel uygulama açıksa öne gelir.

## v0.4.0 (2026-12-14)

### English

- **Gated Hugging Face models are checked before renting a GPU.** Starting a gated model (such as
  BİLGE) without a Hugging Face token now fails locally before allocating or adopting any Colab VM,
  and when a token is configured a bounded, redirect-free preflight verifies token validity and
  repository license access. Invalid tokens, missing license acceptance, missing repos, and
  transient Hugging Face errors are reported distinctly and are no longer misclassified as expired
  Google Colab logins. Service cards show concise Turkish/English guidance with direct links to
  **Settings → Model access → Hugging Face** and the canonical Hugging Face model page instead of
  raw tracebacks or irrelevant GPU switch hints, and saving a token or switching models clears
  stale recoverable error states automatically.

- **Settings** now groups controls into six tabs. The **Model access** wizard guides you through Google Drive and Hugging Face setup, then lets you review your choices without exposing secrets. Advanced OAuth options are under Google Drive. Edits stay in one draft across tabs and steps.

- **Starts no longer lose their machine to the Drive mount.** Since 2026-12-12 Colab removes a
  runtime within seconds after rclone connects to Google Drive from it, so every start with a
  permanent Drive login failed ("session not found", or a 300 s `/health` timeout). Reproduced
  with the plain `colab` CLI on a T4; the app's logs show the same on A100 and G4. The permanent
  login stays local by default. Manual model starts use `colab drivemount` with browser consent
  when caching is enabled. Unattended starts skip consent and continue without the cache.
  `drive_rclone_on_vm: true` in `config.json` tries the old way again.
- **A machine that disappears during startup is requested again.** When Colab no longer lists the
  VM a start obtained, the start goes back to requesting a machine (twice at most) instead of
  failing. Not for a machine you picked yourself, and not for Blender.
- **Defaults are official models.** New installs start on Qwen3.8 27B (official) and Krea 2 Turbo
  (standard). Existing model selections are preserved.
- **No more silent GPU switch.** With no fallback GPU selected, a start used to walk on to other
  accelerators by itself (A100 → H100 → G4), which could land on a far more expensive machine.
  It now waits for the GPU you chose. While it waits, the card asks whether another GPU may be
  tried as well; a GPU you approve (or tick under "Fallback GPUs") is used from the next round,
  without restarting. The fast L4/T4 fallback model follows the same rule.
- **Deploy to a running machine.** Under "Where to run", pick an idle machine with enough VRAM
  to skip the wait for a new VM. This works for machines requested without a model, `colab` CLI
  sessions and browser runtimes. Stopping the service also stops the machine.
- **Request a machine without a model.** Machines → "Request a machine without a model" runs
  the same capacity search for a GPU (plus the fallbacks you tick) with no model attached. An
  idle machine still uses compute units. Keep the dashboard running so it can release the machine
  after 30 minutes if you haven't deployed a service. Switching accounts cancels a pending request.
- **Launching from source.** If you open `run.sh` twice, the second launch waits for the first
  build to finish. Desktop launches show notifications for rebuilds and failures when
  `notify-send` is available.
- **Model picked in a playground is remembered.** Choosing a model in the chat, image or TTS
  playground now saves it as the service's model, so it is still selected after a restart (the
  service card selection was already saved).
- **Fewer boxes inside boxes.** The active VM panel, the boot progress, the High-RAM switch, the
  VM resources and the footer of a service card no longer draw their own frame inside the card; the onboarding steps are plain rows.
- **One "Where to run" field on the service card.** The GPU and Machine selects are merged:
  machines that are already up and fit the model come first ("starts right away"), then the GPU
  types for a new machine; a GPU too small for the model is listed but cannot be picked.
  Fallback GPUs and High-RAM moved into a folded "New machine options" row and are hidden when
  a running machine is picked.
- **A fallback GPU can be approved for one start only.** The "also try H100" prompt no longer
  saves the GPU unless "Use for future starts too" is ticked. Blender always saves it, because
  its VM is reattached only on the configured GPU or a saved fallback.
- **The GPU is remembered per model.** A GPU (and High-RAM) picked by hand is stored for the
  selected model and comes back when that model is selected again, as long as it still fits
  and is offered to the account.
- **A reclaimed VM is no longer replaced by a CPU-only one.** When a VM's session disappeared
  from Colab's list during a start, reconnecting the SSH tunnel made `colab ssh` create a new runtime without a GPU under
  the same name: the start timed out after 300 seconds and that machine stayed up, billing. The
  tunnel is now opened only while the session is still assigned; otherwise the start stops with
  a clear error.
- **A start that times out says why.** While waiting for the worker, a failed read of its log
  on the VM was ignored, so "Timed out after 300s waiting for … /health" gave no clue. The
  failure is now logged and added to the error. A worker that is still writing its log (a slow
  dependency install) is no longer cut off at 300 seconds.
- **Official models.** The chat catalog adds Qwen3.8 27B, Qwen3-VL 32B / 8B / 4B Instruct,
  Qwen3.6 35B-A3B, Gemma 4 12B IT and Gemma 4 E4B IT. Image generation adds Krea 2 Turbo
  for A100 and a 4-bit version for L4.
- **BİLGE (TÜBİTAK BİLGEM).** `BILGEM-AI/Bilge-9B-base` (Turkish 9B base model, not chat-tuned)
  and `BILGEM-AI/Bilge-gemma3-27b-translate` (TR↔EN translation, accepts images), released on
  11 December 2026. Both are gated: accept the Bilge Community License on Hugging Face and set a
  token. Base models without a chat template get a ChatML prompt and no repetition penalty.
- **L4 fallback** keeps BİLGE requests in the same model family.
- **Local API: web pages on other sites are refused.** The OpenAI / Anthropic / MCP routes used
  to send permissive CORS headers, so any page open in your browser could call
  `http://127.0.0.1:8765`; with the API key cleared that was enough to start a paid VM through
  `/mcp`. Requests whose `Host` is not `127.0.0.1`, `localhost` or `[::1]` (DNS rebinding) or
  whose `Origin` is not a loopback page or the app itself now get `403`, and CORS headers go only
  to those local origins. CLI and SDK clients (Claude Code, Codex, OpenAI SDKs, curl) are
  unaffected. Anything else that sends a non-local `Origin` is refused even with a valid key: a
  web UI served from another host, a browser extension, or a desktop app whose pages run under
  `file://` or `app://`.
- **Hugging Face token no longer shown in the log.** When the worker was launched through the
  `colab ssh` fallback, the logged command line and the error message of a failed launch
  contained `HF_TOKEN='hf_…'` in plain text. Both now show `<REDACTED_HF_TOKEN>`.
- **Works without an SSH key in `~/.ssh`.** google-colab-cli refuses `colab ssh` when there is
  no `id_ed25519` / `id_ecdsa`. The app now creates its own key once
  (`<config>/colab-dashboard/ssh/`, never `~/.ssh`) and uses it for the ssh launch fallback and
  the tunnel. An existing key of yours is used as before.
- **Tunnel reconnects during a long model load.** A tunnel that dropped after `/health` had
  already answered failed the whole start ("SSH tunnel exited prematurely") although the worker
  was fine. It is now reopened, and falls back to the HTTPS runtime proxy if that fails too.
- **Cut-off reasoning is not returned as the answer.** With Qwen3-style templates the model
  starts inside `<think>`; when `max_tokens` ran out before `</think>`, the unfinished
  reasoning came back as `content`. It is now `reasoning_content`, and streamed responses send
  reasoning as `reasoning_content` deltas for these models.
- Thanks to @YigitEfe-DEV for reporting and proposing these five fixes (#2, #3, #5, #6, #7).

### Türkçe

- **Kısıtlı erişimli Hugging Face modelleri GPU kiralamadan önce doğrulanır.** Kısıtlı erişimli bir
  model (ör. BİLGE) Hugging Face erişim anahtarı olmadan başlatıldığında artık herhangi bir Colab VM
  atanmadan veya mevcut makine sahiplenilmeden yerelde reddedilir; token giriliyse yönlendirme
  izlemeyen sınırlı bir ön kontrol token geçerliliğini ve lisans erişimini doğrular. Geçersiz
  token, onaylanmamış lisans, bulunamayan depo ve geçici Hugging Face hataları ayrı ayrı bildirilir
  ve artık Google Colab oturum süresi doldu hatasıyla karıştırılmaz. Servis kartları ham hata
  dökümü veya alakasız GPU değiştirme önerisi yerine doğrudan **Ayarlar → Model erişimi →
  Hugging Face** adımına ve modelin Hugging Face sayfasına giden eylemler sunar; token
  kaydedildiğinde veya model değiştirildiğinde eski hata durumu kendiliğinden temizlenir.

- **Ayarlar** artık altı sekmeden oluşuyor. **Model erişimi** sihirbazıyla Google Drive ve Hugging Face ayarlarını yapabilir, ardından gizli bilgiler gösterilmeden seçimlerinizi gözden geçirebilirsiniz. Gelişmiş OAuth seçenekleri Google Drive adımında yer alıyor. Sekmeler ve adımlar arasında geçiş yaptığınızda değişiklikleriniz aynı taslakta korunuyor.

- **Başlatmalar artık Drive bağlama adımında makinesini kaybetmiyor.** 2026-12-12'den beri Colab,
  üzerinde rclone Google Drive'a bağlanan makineyi saniyeler içinde geri alıyor; bu yüzden kalıcı
  Drive girişi olan her başlatma başarısız oluyordu ("session not found" ya da 300 sn `/health`
  zaman aşımı). Düz `colab` CLI ile T4'te yeniden üretildi; uygulama logları A100 ve G4'te
  aynısını gösteriyor. Kalıcı giriş varsayılan olarak bilgisayarda kalır. Önbellek açıksa elle
  başlatılan modeller `colab drivemount` ile tarayıcı onayı ister. Otomatik başlatmalar onay
  beklemeden önbelleksiz devam eder.
  `config.json` içinde `drive_rclone_on_vm: true` eski yolu yeniden dener.
- **Başlatma sırasında kaybolan makine yeniden istenir.** Başlatmanın aldığı makine Colab
  listesinden düşerse başlatma hata vermek yerine makine istemeye geri döner (en fazla iki kez).
  Elle seçtiğiniz makine ve Blender için geçerli değildir.
- **Varsayılanlar resmî modeller.** Yeni kurulumlar Qwen3.8 27B (resmî) ve Krea 2 Turbo
  (standart) ile başlar. Daha önce seçtiğiniz model olduğu gibi kalır.
- **Sessiz GPU değişimi yok.** Yedek GPU seçilmemişken başlatma kendiliğinden başka
  hızlandırıcılara geçiyordu (A100 → H100 → G4) ve çok daha pahalı bir makineye düşebiliyordu.
  Artık seçtiğiniz GPU'yu bekler. Beklerken kart, başka bir GPU'nun da denenip denenmeyeceğini
  sorar; onayladığınız (ya da "Yedek GPU'lar"da işaretlediğiniz) GPU yeniden başlatmadan, bir
  sonraki turdan itibaren kullanılır. Hızlı L4/T4 yedek modeli de aynı kurala uyar.
- **Zaten açık olan makineye kurulum.** Yeni makine beklemeden başlamak için "Nerede çalışsın"
  alanından yeterli VRAM'i olan boşta bir makine seçin. Modelsiz istenen, `colab` CLI ile ya da
  tarayıcıda açılan makineleri kullanabilirsiniz. Servisi durdurmak makineyi de kapatır.
- **Modelsiz makine isteme.** Makineler → "Modelsiz makine iste", aynı kapasite aramasını model
  seçmeden bir GPU (ve işaretlediğiniz yedekler) için yürütür. Boştaki makine de CU harcar.
  Servis kurmadığınız makinenin 30 dakika sonra kapatılabilmesi için uygulamayı açık tutun.
  Hesap değiştirdiğinizde bekleyen makine isteği iptal edilir.
- **Kaynak koddan başlatma.** `run.sh` dosyasını iki kez çalıştırırsanız ikinci başlatma ilk
  derlemenin bitmesini bekler. Masaüstünden başlattığınızda `notify-send` varsa yeniden derleme
  ve derleme hataları için bildirim alırsınız.
- **Playground'da seçilen model hatırlanır.** Sohbet, görsel ve TTS ekranlarında seçilen model
  artık servisin modeli olarak kaydedilir; uygulama yeniden açıldığında seçili gelir (servis
  kartındaki seçim zaten kaydediliyordu).
- **İç içe kutular azaldı.** Aktif VM paneli, açılış ilerlemesi, Yüksek RAM anahtarı, VM
  kaynakları ve servis kartının alt satırı artık kartın içinde ayrı bir çerçeve çizmiyor; kurulum adımları düz satırlar.
- **Servis kartında tek "Nerede çalışsın" alanı.** GPU ve Makine seçimleri birleşti: modele
  yeten açık makineler en üstte ("hemen başlar"), altında yeni makine için GPU türleri; modele
  yetmeyen GPU listede görünür ama seçilemez. Yedek GPU'lar ve Yüksek RAM, katlanmış "Yeni
  makine seçenekleri" satırına taşındı ve açık bir makine seçildiğinde gizlenir.
- **Yedek GPU yalnızca tek başlatma için onaylanabilir.** "H100 de dene" istemi, "Sonraki
  başlatmalarda da kullan" işaretlenmedikçe GPU'yu artık kaydetmez. Blender'da her zaman
  kaydedilir, çünkü VM'sine yalnızca ayarlı GPU'da veya kayıtlı bir yedekte yeniden bağlanılır.
- **GPU model başına hatırlanır.** Elle seçilen GPU (ve Yüksek RAM) seçili model için saklanır
  ve o model yeniden seçildiğinde geri gelir; modele hâlâ yetiyorsa ve hesaba sunuluyorsa.
- **Geri alınan VM'nin yerine sessizce CPU'lu makine açılmaz.** Bir VM'nin oturumu
  başlatma sırasında Colab'in listesinden düştüğünde SSH tüneli yeniden bağlanırken `colab ssh` aynı adla GPU'suz yeni bir
  makine oluşturuyordu: başlatma 300 saniye sonra zaman aşımına uğruyor, o makine de açık kalıp
  kredi harcıyordu. Tünel artık oturum hâlâ atanmışsa kurulur; değilse başlatma açık bir hatayla
  durur.
- **Zaman aşımına uğrayan başlatma nedenini söyler.** Worker beklenirken VM'deki logunun
  okunamaması yok sayılıyordu; "Timed out after 300s waiting for … /health" hiçbir ipucu
  vermiyordu. Hata artık günlüğe yazılır ve mesaja eklenir. Loguna hâlâ yazan bir worker
  (yavaş bağımlılık kurulumu) 300 saniyede kesilmez.
- **Resmî modeller.** Sohbet kataloğuna Qwen3.8 27B, Qwen3-VL 32B / 8B / 4B Instruct,
  Qwen3.6 35B-A3B, Gemma 4 12B IT ve Gemma 4 E4B IT eklendi. Görsel üretime A100 için
  Krea 2 Turbo ve L4 için bu modelin 4 bitlik sürümü eklendi.
- **BİLGE (TÜBİTAK BİLGEM).** 11 Aralık 2026'da yayımlanan `BILGEM-AI/Bilge-9B-base` (Türkçe 9B
  temel model, sohbet için eğitilmemiş) ve `BILGEM-AI/Bilge-gemma3-27b-translate` (TR↔EN çeviri,
  görsel kabul eder). İkisi de erişim onaylı: Hugging Face'te Bilge Topluluk Lisansı'nı kabul edip
  token girin. Sohbet şablonu olmayan temel modeller ChatML istemiyle ve tekrar cezası olmadan
  çalışır.
- **L4’e otomatik geçiş** BİLGE isteklerini aynı model ailesinde tutar.
- **Yerel API: başka sitelerdeki web sayfaları reddediliyor.** OpenAI / Anthropic / MCP rotaları
  serbest CORS başlıkları gönderiyordu; tarayıcınızda açık olan herhangi bir sayfa
  `http://127.0.0.1:8765` adresini çağırabiliyordu. API anahtarı silinmişse bu, `/mcp` üzerinden
  ücretli bir VM başlatmaya yetiyordu. Artık `Host` değeri `127.0.0.1`, `localhost` veya `[::1]`
  olmayan (DNS rebinding) ya da `Origin` değeri yerel bir sayfa veya uygulamanın kendisi olmayan
  istekler `403` alıyor; CORS başlıkları yalnızca bu yerel kaynaklara gidiyor. CLI ve SDK
  istemcileri (Claude Code, Codex, OpenAI SDK'ları, curl) etkilenmez. Yerel olmayan bir `Origin`
  gönderen diğer her şey, anahtar doğru olsa bile reddedilir: başka bir sunucudan yayınlanan web
  arayüzü, tarayıcı eklentisi ya da sayfaları `file://` veya `app://` altında çalışan masaüstü
  uygulaması.
- **Hugging Face token'ı artık logda görünmüyor.** Worker `colab ssh` yedek yoluyla
  başlatıldığında loglanan komut satırı ve başarısız başlatmanın hata mesajı `HF_TOKEN='hf_…'`
  değerini düz metin içeriyordu. İkisi de artık `<REDACTED_HF_TOKEN>` gösteriyor.
- **`~/.ssh` içinde SSH anahtarı olmadan çalışıyor.** google-colab-cli, `id_ed25519` /
  `id_ecdsa` yoksa `colab ssh` komutunu reddediyor. Uygulama artık kendi anahtarını bir kez
  üretiyor (`<config>/colab-dashboard/ssh/`, `~/.ssh` değil) ve ssh başlatma yedeği ile tünelde
  onu kullanıyor. Kendi anahtarınız varsa eskisi gibi o kullanılır.
- **Uzun model yüklemesinde tünel yeniden bağlanıyor.** `/health` bir kez cevap verdikten sonra
  kopan tünel, worker sorunsuz olduğu hâlde başlatmanın tamamını hataya düşürüyordu ("SSH tunnel
  exited prematurely"). Tünel artık yeniden açılıyor; o da olmazsa HTTPS runtime proxy'sine
  geçiliyor.
- **Yarım kalan muhakeme cevap olarak dönmüyor.** Qwen3 tarzı şablonlarda model `<think>` içinde
  başlar; `max_tokens`, `</think>` gelmeden dolduğunda bitmemiş muhakeme `content` olarak
  dönüyordu. Artık `reasoning_content` olarak dönüyor; akışlı cevaplarda da bu modellerin
  muhakemesi `reasoning_content` parçalarıyla gönderiliyor.
- Bu beş düzeltmeyi bildirip öneren @YigitEfe-DEV'e teşekkürler (#2, #3, #5, #6, #7).

## v0.3.0 (2026-12-11)

### English

#### New: Blender GPU pipeline

- **Blender service.** A fourth service runs a persistent headless Blender (`bpy`) session on a
  Colab GPU: Blender 5.2.5 LTS by default, 4.5.17 LTS as the backup build. Default GPU is L4 with
  T4 as fallback; A100 and H100 only on request. Rendering uses Cycles (OptiX, then CUDA, then
  CPU).
- **CLI.** `colab-dashboard blender <command>`, also available as `colab-blender`: `status`,
  `start`, `stop`, `restore`, `exec`, `preview`, `render`, `export` (`glb`, `obj.zip`, `fbx`,
  `stl`, `blend`), `scene`, `reset`, `save`, `open`, `push`, `pull`, `ls`, `batch`, `job`,
  `cancel` and `flush`. `--help` for all commands, `<command> --help` for one, `--version`.
  The `.deb` package ships `/usr/bin/colab-blender`; other builds install the shortcut from the
  Blender card.
- **Agent skill.** The Blender card installs the `colab-blender` skill for Claude Code, Codex
  (`~/.agents/skills`), Antigravity or a custom skills folder. Symlinked or externally managed
  copies are never overwritten; edited copies are backed up first.
- **Batch render to Google Drive.** `batch --blend drive:... --out drive:... --frames 1-60,70`
  writes `frame_####.png` into a Drive folder and resumes on rerun.
- **Dashboard.** A Blender service card with GPU, Blender version, render device, Drive and
  unsaved-scene badges, a copyable CLI command, the skill dialog and the CLI shortcut button.

#### CLI exit codes

| Code | Meaning |
| --- | --- |
| 0 | Success |
| 1 | Job failed, job cancelled from another client, or `stop` failed or was declined |
| 2 | Usage error |
| 3 | Auth or config error |
| 4 | Server-side timeout |
| 5 | App not reachable |
| 6 | Service not ready, or a start was refused |
| 7 | Drive missing or Drive I/O error |
| 8 | VM or job lost |
| 75 | Job, start or stop still running |
| 130 | Cancelled with Ctrl+C |

#### Data safety

- A scene that is not saved to Drive is downloaded to `<app cache>/blender-rescue/` before
  every stop: user, idle timeout, CU guardrail and "stop all". The guardrail and "stop all"
  paths allow 60 seconds for this, which may be too short for a large scene.
- `colab-blender restore` loads a rescue copy into a new session. `flush` forces and verifies
  the Drive upload.
- Closing the app does not stop the Blender VM. After reopening the app, `start` re-attaches to
  the running scene. A Blender VM stuck in an error state is stopped automatically after the idle
  period.
- `start --gpu X` is refused while a session runs on another GPU; the session is left as it is.
- `push`, `pull` and `ls` refuse a `drive:` prefix and print the working form
  (`--root drive`), so a file is never reported as uploaded to Drive when it is not.
- Desktop notifications say what happened: rescue copy saved or failed, idle VM stopped, VM in
  an error state stopped (or could not be stopped and may still be billing).

#### Google Drive

- **Your own Google OAuth client** for the permanent Drive login (Settings, or
  `drive_client_id` and `drive_client_secret` in the config). Empty keeps rclone's shared
  client. The secret reaches rclone through the environment and is redacted from logs,
  diagnostics exports and the MCP status resource.
- A failed, abandoned or timed-out Drive login keeps the previous login.
- The saved login can be removed while the model cache is off.

#### Security

- The Blender API accepts only loopback requests with its own key (`COLAB_BLENDER_API_KEY` or
  the `blender_api_key` file, mode 0600). It has no CORS and rejects browser requests. There is
  no `--api-key` flag.
- The app and the VM share a random worker token per launch. It is uploaded as a file and never
  appears in a command line or an environment variable.
- The Blender VM does not receive the Hugging Face token.
- Release builds load only the worker scripts embedded in the binary.
- `config.json` is written with mode 0600.
- The MCP stdio bridge sends the configured API key only to a loopback address.
- The in-app updater installs only downloads from GitHub hosts whose SHA-256 checksum verifies.
- Blender keys and worker tokens are redacted in logs and diagnostics exports.

#### App

- Stable error codes: commands fail with `{code, message}` and the UI shows a localized
  (TR/EN) text for each code. Notifications and MCP activity text are localized the same way.
- First-run setup checklist and a short tour per page, replayable from the `?` menu.
- One name per service everywhere, one unit for the CU rate ("CU/h", "CU/sa" in Turkish), and
  a service grid that fits the default window.
- Dialogs take keyboard focus, keep Tab inside, close on Escape and give focus back. Every
  icon-only button has an accessible name.
- The daily CU window resets at local midnight instead of UTC.
- Gateway requests carry an `x-request-id` that also appears in worker logs.
- Worker Python packages are pinned per service.
- `./run.sh` restarts only the desktop app. It no longer stops the MCP bridge or a running
  `colab-blender` command.

#### Validation

- Run end to end on a real Colab VM on 2026-12-11: Blender 5.2.5 on a **Tesla T4** with Cycles
  on **OptiX**. This T4 run is the live gate accepted for this release.
- **L4, the default GPU, has not been validated on a live VM yet**, because no L4 was available
  during the run and the app fell back to T4. A100, H100 and G4 have not been run live, and
  neither has the 4.5 LTS backup build through the full pipeline.
- The live run was on Linux; the Windows build has not been run against a live VM.

#### Known limits

- Cycles only: no EEVEE. No `.gltf` export (use `.glb`). No pass-through of raw Blender command
  lines.
- `exec` runs as root on the VM and can read and write the **whole** mounted Drive. Run only
  code you trust.
- When Drive is mounted with the notebook Drive client instead of the saved rclone login, an
  upload cannot be verified (`unverified`), so `stop` always takes a rescue copy.
- A100 and H100 compile Cycles kernels at first use, which can take several minutes.
- `push` is limited to 64 MiB and writes to the VM workspace only.
- On Windows, output in an interactive console can mix with the prompt.
- Downgrading to an older app version drops the Blender settings from `config.json`; a copy of
  the newer file is kept as `config.json.unreadable.<ms>`.

### Türkçe

#### Yeni: Blender GPU hattı

- **Blender servisi.** Dördüncü servis, bir Colab GPU'sunda kalıcı ve ekransız bir Blender
  (`bpy`) oturumu çalıştırır: varsayılan Blender 5.2.5 LTS, yedek derleme 4.5.17 LTS.
  Varsayılan GPU L4, yedeği T4; A100 ve H100 yalnızca istenirse kullanılır. Render için Cycles
  kullanılır (önce OptiX, sonra CUDA, sonra CPU).
- **CLI.** `colab-dashboard blender <komut>`, kısa adıyla `colab-blender`: `status`, `start`,
  `stop`, `restore`, `exec`, `preview`, `render`, `export` (`glb`, `obj.zip`, `fbx`, `stl`,
  `blend`), `scene`, `reset`, `save`, `open`, `push`, `pull`, `ls`, `batch`, `job`, `cancel` ve
  `flush`. Tüm komutlar için `--help`, tek komut için `<komut> --help`, sürüm için `--version`.
  `.deb` paketi `/usr/bin/colab-blender` dosyasını kurar; diğer derlemelerde kısayol Blender
  kartından kurulur.
- **Agent skill'i.** Blender kartı `colab-blender` skill'ini Claude Code, Codex
  (`~/.agents/skills`), Antigravity veya seçtiğiniz bir skill klasörü için kurar. Sembolik
  bağlantılı veya başka bir araçla yönetilen kopyaların üzerine yazılmaz; elle değiştirilmiş
  kopyalar önce yedeklenir.
- **Google Drive'a toplu render.** `batch --blend drive:... --out drive:... --frames 1-60,70`
  komutu `frame_####.png` dosyalarını bir Drive klasörüne yazar; yeniden çalıştırıldığında
  kaldığı yerden devam eder.
- **Pano.** GPU, Blender sürümü, render aygıtı, Drive ve kaydedilmemiş sahne rozetlerini,
  kopyalanabilir CLI komutunu, skill penceresini ve CLI kısayolu düğmesini içeren bir Blender
  servis kartı.

#### CLI çıkış kodları

| Kod | Anlamı |
| --- | --- |
| 0 | Başarılı |
| 1 | İş başarısız oldu, başka bir istemci işi iptal etti veya `stop` başarısız oldu ya da reddedildi |
| 2 | Kullanım hatası |
| 3 | Kimlik doğrulama veya yapılandırma hatası |
| 4 | Sunucu tarafında zaman aşımı |
| 5 | Uygulamaya ulaşılamıyor |
| 6 | Servis hazır değil veya başlatma reddedildi |
| 7 | Drive bağlı değil veya Drive G/Ç hatası |
| 8 | VM veya iş kayboldu |
| 75 | İş, başlatma veya durdurma hâlâ sürüyor |
| 130 | Ctrl+C ile iptal edildi |

#### Veri güvenliği

- Drive'a kaydedilmemiş sahne her durdurmadan önce `<uygulama önbelleği>/blender-rescue/`
  klasörüne indirilir: kullanıcı durdurması, boşta kalma süresi, CU sınırı ve "tümünü durdur".
  CU sınırı ve "tümünü durdur" yollarında bunun için 60 saniye vardır; büyük sahnelerde bu süre
  yetmeyebilir.
- `colab-blender restore` kurtarma kopyasını yeni bir oturuma yükler. `flush` Drive'a
  yüklemeyi zorlar ve doğrular.
- Uygulamayı kapatmak Blender VM'ini durdurmaz. Uygulama yeniden açıldığında `start`, çalışan
  sahneye yeniden bağlanır. Hata durumunda kalan bir Blender VM'i boşta kalma süresi dolunca
  kendiliğinden durdurulur.
- Oturum başka bir GPU'da çalışırken `start --gpu X` reddedilir; oturuma dokunulmaz.
- `push`, `pull` ve `ls` komutları `drive:` önekini reddeder ve doğru yazımı gösterir
  (`--root drive`); böylece Drive'a ulaşmayan bir dosya için yüklendi denmez.
- Masaüstü bildirimleri ne olduğunu söyler: kurtarma kopyası kaydedildi veya kaydedilemedi,
  boşta kalan VM durduruldu, hata durumundaki VM durduruldu (ya da durdurulamadı ve hâlâ
  ücretlendiriliyor olabilir).

#### Google Drive

- Kalıcı Drive oturumu için **kendi Google OAuth istemciniz** (Ayarlar'dan veya yapılandırmadaki
  `drive_client_id` ve `drive_client_secret` ile). Boş bırakılırsa rclone'un ortak istemcisi
  kullanılır. Gizli anahtar rclone'a ortam değişkeniyle verilir; günlüklerde, tanılama
  dışa aktarımlarında ve MCP durum kaynağında gizlenir.
- Başarısız olan, yarıda bırakılan veya zaman aşımına uğrayan bir Drive girişi önceki oturumu
  silmez.
- Kayıtlı oturum, model önbelleği kapalıyken de kaldırılabilir.

#### Güvenlik

- Blender API'si yalnızca yerel makineden (loopback) gelen ve kendi anahtarını taşıyan
  istekleri kabul eder (`COLAB_BLENDER_API_KEY` veya 0600 izinli `blender_api_key` dosyası).
  CORS yoktur, tarayıcı istekleri reddedilir. `--api-key` seçeneği yoktur.
- Uygulama ile VM arasında her başlatmada rastgele bir worker token'ı kullanılır. Token dosya
  olarak yüklenir; komut satırında veya ortam değişkeninde yer almaz.
- Blender VM'ine Hugging Face token'ı gönderilmez.
- Release derlemeleri yalnızca programın içine gömülü worker betiklerini yükler.
- `config.json` 0600 izniyle yazılır.
- MCP stdio köprüsü, yapılandırmadaki API anahtarını yalnızca yerel adrese gönderir.
- Uygulama içi güncelleyici yalnızca GitHub'dan indirilen ve SHA-256 sağlaması doğrulanan
  dosyaları kurar.
- Blender anahtarları ve worker token'ları günlüklerde ve tanılama dışa aktarımlarında
  gizlenir.

#### Uygulama

- Kalıcı hata kodları: komutlar `{code, message}` ile hata verir, arayüz her kod için
  Türkçe/İngilizce bir metin gösterir. Bildirimler ve MCP etkinlik metinleri de aynı şekilde
  çevrilir.
- İlk çalıştırmada kurulum listesi ve her sayfa için kısa bir tur; `?` menüsünden yeniden
  başlatılabilir.
- Her servisin her yerde tek adı, CU hızı için tek birim ("CU/sa", İngilizcede "CU/h") ve
  varsayılan pencereye sığan servis ızgarası.
- Pencereler klavye odağını alır, Tab'ı içeride tutar, Escape ile kapanır ve odağı geri verir.
  Yalnızca simgeden oluşan her düğmenin erişilebilir bir adı vardır.
- Günlük CU penceresi UTC yerine yerel gece yarısında sıfırlanır.
- Gateway istekleri, worker günlüklerinde de görünen bir `x-request-id` taşır.
- Worker Python paketlerinin sürümleri servis bazında sabitlendi.
- `./run.sh` yalnızca masaüstü uygulamasını yeniden başlatır; MCP köprüsünü veya çalışan bir
  `colab-blender` komutunu artık durdurmaz.

#### Doğrulama

- 2026-12-11'de gerçek bir Colab VM'inde uçtan uca çalıştırıldı: **Tesla T4** üzerinde Blender
  5.2.5, Cycles **OptiX** ile. Bu sürüm için kabul edilen canlı doğrulama bu T4
  çalıştırmasıdır.
- **Varsayılan GPU olan L4 henüz canlı bir VM'de doğrulanmadı**: çalıştırma sırasında boş L4
  yoktu ve uygulama T4'e geçti. A100, H100 ve G4 canlı çalıştırılmadı; 4.5 LTS yedek
  derlemesi de hattın tamamından geçirilmedi.
- Canlı çalıştırma Linux'ta yapıldı; Windows derlemesi canlı bir VM'e karşı çalıştırılmadı.

#### Bilinen kısıtlar

- Yalnızca Cycles: EEVEE yok. `.gltf` dışa aktarımı yok (`.glb` kullanın). Ham Blender komut
  satırı aktarımı yok.
- `exec` VM'de root olarak çalışır ve bağlı Drive'ın **tamamını** okuyup yazabilir. Yalnızca
  güvendiğiniz kodu çalıştırın.
- Drive, kayıtlı rclone oturumu yerine not defteri Drive istemcisiyle bağlandığında yükleme
  doğrulanamaz (`unverified`); bu yüzden `stop` her zaman kurtarma kopyası alır.
- A100 ve H100, Cycles çekirdeklerini ilk kullanımda derler; bu birkaç dakika sürebilir.
- `push` 64 MiB ile sınırlıdır ve yalnızca VM çalışma alanına yazar.
- Windows'ta etkileşimli konsolda çıktı komut istemiyle karışabilir.
- Daha eski bir uygulama sürümüne dönülürse Blender ayarları `config.json` dosyasından
  silinir; yeni dosyanın bir kopyası `config.json.unreadable.<ms>` adıyla saklanır.
