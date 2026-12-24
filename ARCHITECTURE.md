# Mimari

Bu belge, özellikle Qt'den bağımsız `cs-egui` uygulamasının güncel düzenini
ve ortak çekirdekle ilişkisini açıklar. Qt/QML uygulaması da aynı çalışma
alanında kalır; `cs-egui` onun yerine geçen bir bağımlılık değildir.

## Çalışma alanı

| Dizin | Sorumluluk |
| --- | --- |
| `crates/cs-engine` | Devre modeli, düzenleme/geçmiş, dosya biçimleri, çizim, analog ve dijital simülasyon, bileşenler ve başlıksız CLI. |
| `crates/cs-mcu` | Rust ile yazılmış mikrodenetleyici işlemci ve çevre birimi modelleri. |
| `crates/cs-qemu` | Harici QEMU süreçleriyle ortak bellek üzerinden haberleşme. |
| `crates/cs-script` | C++ AngelScript motoruna Rust bağlantısı. |
| `crates/cs-app` ve `qml` | Qt Quick/QML uygulama kabuğu ve onun yerel bütünleşmeleri. |
| `crates/cs-egui` | Qt gerektirmeyen egui/wgpu uygulama kabuğu. |

Qt'siz kabuk, tüm bağımlılıkların saf Rust olduğu anlamına gelmez:
örneğin AngelScript C++ kullanır ve QEMU harici bir bileşendir.

## egui uygulaması

Dosyalar `crates/cs-egui/src` altındadır. `Viewer` ve başlangıç kodu
`main.rs` içinde kalır; farklı dosyalardaki `impl Viewer` blokları aynı
uygulama durumunu yönetir. Alt modüllerin erişimi uygulama sınırıyla
sınırlıdır; ayrı bir genel kütüphane API'si oluşturulmamıştır.

| Dosya | Sorumluluk |
| --- | --- |
| `main.rs` | Başlatma, ortak `Viewer` durumu ve kabuklar arasında paylaşılan uygulama türleri. |
| `app_update.rs` | Her egui karesinin sırası, menü/araç çubuğu, yardımcı pencereler ve uygulama durumunun eşgüdümü. |
| `app_document.rs` | Yeni/aç/kaydet/kapat akışı, bekleyen işlemler ve belge iletişim kutuları. |
| `file_actions.rs` | Devre ve cihaz dosyalarının doğrulanması, okunması, kaydı ve görüntü dışa aktarımı. |
| `app_simulation.rs` | İşçinin başlatılması/durdurulması, olayların UI'ya aktarılması ve EEPROM dönüşü. |
| `simulation.rs` | Ayrı iş parçacığındaki simülasyon, komutlar, olaylar ve son canlı kare. |
| `canvas_view.rs` | Merkez tuvalde olayların sıralanması, komut sonuçları ve çizimin sunulması. |
| `canvas_input.rs` | Seçim, sürükleme, yol çizimi, gezinme ve canlı fare/klavye girdileri. |
| `canvas_render.rs` | Vello sahnesinin paylaşılan GPU dokusuna çizimi ve kare önbelleği. |
| `main_menu.rs`, `editor_menu.rs`, `status_bar.rs` | Ana menü/kısayollar, bağlam menüsü/düzenleme komutları ve durum çubuğu. |
| `properties.rs`, `circuit_settings.rs`, `app_settings.rs` | Bileşen özellikleri, devre ayarları ve uygulama ayarları. |
| `app_devices.rs` | MCU, bellek, medya ve paket işlemlerinin dosya seçici ve diyaloglarla koordinasyonu. |
| `component_library.rs` | Bileşen kataloğu, palet ve yerleştirme önizlemesi. |
| `monitor.rs`, `peripheral_monitor.rs`, `memory.rs` | MCU register/bellek tabloları, seri çevre birimleri ve bileşen belleği penceresi. |
| `instruments.rs`, `simulation_info.rs` | Ölçüm pencereleri ve simülasyon telemetrisi. |
| `ac_sweep.rs`, `dc_sweep.rs` | AC ve DC analiz pencereleri ve kendi analiz işlemleri. |
| `media.rs`, `package_files.rs`, `package_pins.rs` | Medya, paket dosyası ve paket pini işlemlerinin uygulama tarafı. |
| `tests.rs`, `tests/` | Ortak test yardımcıları ve belge, editör, menü, izleme, girdi ve çizim testleri. Diğer modüllerin kendi testleri ilgili dosyadadır. |

## Temel veri akışı ve değişmezler

1. **Belge:** Dosya işlemleri `file_actions.rs` içinden ortak `Canvas`'a
   ulaşır. Açma önce kopya üzerinde denenir; başarısızlık açık belgeyi korur.
   Kayıtta diskteki metin son bilinen kaynakla karşılaştırılır. Farklı Kaydet,
   göreli kaynakları korumak için mevcut belgenin klasörünü kullanır ve var olan
   dosyayı ezmez. `app_document.rs`, kaydedilmemiş değişiklikler için bekleyen
   yeni/aç/kapat işlemini kullanıcı kararı sonrasına bırakır.
2. **Düzenleme:** `app_update.rs` önce işçi olaylarını tüketir, sonra menü ve
   düzenleme izinlerini hesaplar. `canvas_view.rs` yerleştirme, editör girdisi,
   komutlar ve canlı girdileri sırayla işler. `canvas_input.rs` olayları
   çekirdeğin `Canvas` API'sine çevirir; değişiklik ve geçmiş çekirdeğe aittir.
   Simülasyon çalışırken veya duraklatılmışken devre düzenlemesi kilitli kalır.
3. **Simülasyon:** `app_simulation.rs` kaynağı ve arama bağlamını `Worker`'a
   verir. `simulation.rs` işçi içinde ayrı bir `Canvas` oluşturur; UI ile
   komut/olay kanalları, görünüm bilgisi ve son kare paylaşılır. Bu ayrım
   `Canvas`'ı iş parçacıkları arasında taşımayı gerektirmez. Durdurmada gelen
   EEPROM verisi doğrulandıktan sonra düzenleme belgesine uygulanır.
4. **Çizim:** Düzenleme sahnesi veya eşleşen canlı Vello sahnesi
   `canvas_render.rs` tarafından egui ile aynı wgpu cihazındaki dokuya
   çizilir. Normal görüntüleme yolunda GPU'dan CPU'ya geri okuma yapılmaz.
   Pencere yalnızca taşındığında önbellek, görünüm ve kirli durum uygunsa
   yeniden kullanılabilir.
5. **Odak ve girdiler:** `ui.input` kapanışı egui context kilidini tutar.
   Yeniden kilit alabilecek odak sorguları dışında yapılır; aksi halde uygulama
   kilitlenebilir. Yakalanmış sürükleme ve canlı tuşlar odak kaybında uygun
   biçimde tamamlanır veya bırakılır.

## Doğrulama

Qt'siz uygulama için `cargo check -p cs-egui` ve `cargo test -p cs-egui`
kullanılabilir. Bazı çizim testleri uygun GPU yoksa kendilerini atlayabilir;
başarılı otomatik testler tüm yerel dosya seçicilerinin veya etkileşimli
pencere davranışının elle doğrulandığı anlamına gelmez.
