//! Pure-Rust localization catalog & string lookup shared by Windows Client,
//! Windows Host, and Android WebView.
//!
//! Language definitions are embedded directly from
//! `packages/localization/languages.json`.

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

/// Embedded canonical language registry (`packages/localization/languages.json`).
pub const LANGUAGES_JSON: &str = include_str!("../../../packages/localization/languages.json");

/// Parsed representation of `packages/localization/languages.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanguageCatalog {
    pub schema_version: u32,
    pub fallback: String,
    pub system_option: String,
    pub languages: Vec<LanguageSpec>,
}

/// A single supported UI language entry from `languages.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanguageSpec {
    pub code: String,
    pub android: String,
    pub windows: String,
    pub name: String,
}

static CATALOG: OnceLock<LanguageCatalog> = OnceLock::new();

/// Returns the parsed, cached language catalog embedded from `languages.json`.
pub fn catalog() -> &'static LanguageCatalog {
    CATALOG.get_or_init(|| {
        serde_json::from_str(LANGUAGES_JSON)
            .expect("embedded packages/localization/languages.json must be valid JSON")
    })
}

/// Returns all supported languages declared in `languages.json`.
pub fn supported_languages() -> &'static [LanguageSpec] {
    &catalog().languages
}

/// Resolves a BCP-47, Windows, or Android locale tag to a supported [`LanguageSpec`].
///
/// Resolution order:
/// 1. Exact match (case-insensitive, `_` normalized to `-`) against `code`, `windows`, or `android`.
/// 2. Traditional Chinese script/region aliases (`zh-hant`, `zh-hk`, `zh-mo`) -> `zh-TW`.
/// 3. Base language prefix match (e.g. `en-GB` -> `en-US`, `zh` -> `zh-CN`, `es-ES` -> `es-419`).
/// 4. Catalog `fallback` (`en-US`).
pub fn resolve_language(tag: &str) -> &'static LanguageSpec {
    let cat = catalog();
    let normalized = tag.trim().replace('_', "-").to_ascii_lowercase();

    if !normalized.is_empty() && normalized != cat.system_option.to_ascii_lowercase() {
        // 1. Exact match on canonical code, Windows tag, or Android tag.
        if let Some(spec) = cat.languages.iter().find(|lang| {
            lang.code.eq_ignore_ascii_case(&normalized)
                || lang.windows.eq_ignore_ascii_case(&normalized)
                || lang.android.eq_ignore_ascii_case(&normalized)
        }) {
            return spec;
        }

        // 2. Traditional Chinese script/region variants.
        if normalized.starts_with("zh-hant")
            || normalized.starts_with("zh-hk")
            || normalized.starts_with("zh-mo")
        {
            if let Some(spec) = cat
                .languages
                .iter()
                .find(|lang| lang.code.eq_ignore_ascii_case("zh-TW"))
            {
                return spec;
            }
        }

        // 3. Base language prefix match (e.g. "en-GB" -> "en-US", "zh" -> "zh-CN").
        let base = normalized.split('-').next().unwrap_or("");
        if !base.is_empty() {
            if let Some(spec) = cat.languages.iter().find(|lang| {
                lang.android.eq_ignore_ascii_case(base)
                    || lang
                        .code
                        .split('-')
                        .next()
                        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(base))
            }) {
                return spec;
            }
        }
    }

    // 4. Fallback language from catalog.
    cat.languages
        .iter()
        .find(|lang| lang.code.eq_ignore_ascii_case(&cat.fallback))
        .unwrap_or_else(|| {
            cat.languages
                .first()
                .expect("languages.json must declare at least one language")
        })
}

/// Looks up a shared UI localization key for the given locale tag.
///
/// Fallback chain:
/// 1. Resolved canonical locale (e.g. `zh-CN`, `zh-TW`, `ja-JP`, `en-US`).
/// 2. Catalog fallback locale (`en-US`).
/// 3. The `key` itself (guaranteed non-empty if `key` is non-empty).
pub fn translate<'a>(locale: &str, key: &'a str) -> &'a str {
    let resolved = resolve_language(locale);
    if let Some(value) = lookup_exact(resolved.code.as_str(), key) {
        return value;
    }
    let fallback_code = catalog().fallback.as_str();
    if let Some(value) = lookup_exact(fallback_code, key) {
        return value;
    }
    key
}

/// Stateful helper bound to a resolved [`LanguageSpec`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Translator {
    language: &'static LanguageSpec,
}

impl Translator {
    /// Creates a translator for the requested locale tag (with catalog fallback).
    pub fn new(locale: &str) -> Self {
        Self {
            language: resolve_language(locale),
        }
    }

    /// Returns the resolved [`LanguageSpec`].
    pub const fn language(&self) -> &'static LanguageSpec {
        self.language
    }

    /// Translates `key` using the bound locale, falling back to `en-US` and then `key`.
    pub fn t<'a>(&self, key: &'a str) -> &'a str {
        if let Some(value) = lookup_exact(self.language.code.as_str(), key) {
            return value;
        }
        let fallback_code = catalog().fallback.as_str();
        if let Some(value) = lookup_exact(fallback_code, key) {
            return value;
        }
        key
    }
}

/// All 20 canonical UI localization keys shared across platforms.
pub const CANONICAL_KEYS: &[&str] = &[
    "app.name",
    "action.connect",
    "action.disconnect",
    "action.cancel",
    "action.save",
    "action.close",
    "action.copy",
    "action.refresh",
    "action.add_device",
    "nav.devices",
    "nav.settings",
    "nav.about",
    "status.online",
    "status.offline",
    "status.connecting",
    "theme.system",
    "theme.light",
    "theme.dark",
    "host.title",
    "host.invite_qr",
];

fn lookup_exact(code: &str, key: &str) -> Option<&'static str> {
    match code {
        "en-US" => lookup_en_us(key),
        "zh-CN" => lookup_zh_cn(key),
        "zh-TW" => lookup_zh_tw(key),
        "ja-JP" => lookup_ja_jp(key),
        "ko-KR" => lookup_ko_kr(key),
        "de-DE" => lookup_de_de(key),
        "fr-FR" => lookup_fr_fr(key),
        "es-419" => lookup_es_419(key),
        "pt-BR" => lookup_pt_br(key),
        "ru-RU" => lookup_ru_ru(key),
        "pl-PL" => lookup_pl_pl(key),
        "tr-TR" => lookup_tr_tr(key),
        _ => None,
    }
}

fn lookup_en_us(key: &str) -> Option<&'static str> {
    match key {
        "app.name" => Some("PiuLink"),
        "action.connect" => Some("Connect"),
        "action.disconnect" => Some("Disconnect"),
        "action.cancel" => Some("Cancel"),
        "action.save" => Some("Save"),
        "action.close" => Some("Close"),
        "action.copy" => Some("Copy"),
        "action.refresh" => Some("Refresh"),
        "action.add_device" => Some("Add Device"),
        "nav.devices" => Some("Devices"),
        "nav.settings" => Some("Settings"),
        "nav.about" => Some("About"),
        "status.online" => Some("Online"),
        "status.offline" => Some("Offline"),
        "status.connecting" => Some("Connecting..."),
        "theme.system" => Some("Follow System"),
        "theme.light" => Some("Light"),
        "theme.dark" => Some("Dark"),
        "host.title" => Some("This Computer"),
        "host.invite_qr" => Some("Invite QR Code"),
        _ => None,
    }
}

fn lookup_zh_cn(key: &str) -> Option<&'static str> {
    match key {
        "app.name" => Some("PiuLink"),
        "action.connect" => Some("连接"),
        "action.disconnect" => Some("断开连接"),
        "action.cancel" => Some("取消"),
        "action.save" => Some("保存"),
        "action.close" => Some("关闭"),
        "action.copy" => Some("复制"),
        "action.refresh" => Some("刷新"),
        "action.add_device" => Some("添加设备"),
        "nav.devices" => Some("设备"),
        "nav.settings" => Some("设置"),
        "nav.about" => Some("关于"),
        "status.online" => Some("在线"),
        "status.offline" => Some("离线"),
        "status.connecting" => Some("正在连接..."),
        "theme.system" => Some("跟随系统"),
        "theme.light" => Some("浅色"),
        "theme.dark" => Some("深色"),
        "host.title" => Some("本机"),
        "host.invite_qr" => Some("邀请二维码"),
        _ => None,
    }
}

fn lookup_zh_tw(key: &str) -> Option<&'static str> {
    match key {
        "app.name" => Some("PiuLink"),
        "action.connect" => Some("連線"),
        "action.disconnect" => Some("中斷連線"),
        "action.cancel" => Some("取消"),
        "action.save" => Some("儲存"),
        "action.close" => Some("關閉"),
        "action.copy" => Some("複製"),
        "action.refresh" => Some("重新整理"),
        "action.add_device" => Some("新增裝置"),
        "nav.devices" => Some("裝置"),
        "nav.settings" => Some("設定"),
        "nav.about" => Some("關於"),
        "status.online" => Some("線上"),
        "status.offline" => Some("離線"),
        "status.connecting" => Some("正在連線..."),
        "theme.system" => Some("跟隨系統"),
        "theme.light" => Some("淺色"),
        "theme.dark" => Some("深色"),
        "host.title" => Some("本機"),
        "host.invite_qr" => Some("邀請 QR Code"),
        _ => None,
    }
}

fn lookup_ja_jp(key: &str) -> Option<&'static str> {
    match key {
        "app.name" => Some("PiuLink"),
        "action.connect" => Some("接続"),
        "action.disconnect" => Some("切断"),
        "action.cancel" => Some("キャンセル"),
        "action.save" => Some("保存"),
        "action.close" => Some("閉じる"),
        "action.copy" => Some("コピー"),
        "action.refresh" => Some("更新"),
        "action.add_device" => Some("デバイスを追加"),
        "nav.devices" => Some("デバイス"),
        "nav.settings" => Some("設定"),
        "nav.about" => Some("このアプリについて"),
        "status.online" => Some("オンライン"),
        "status.offline" => Some("オフライン"),
        "status.connecting" => Some("接続中..."),
        "theme.system" => Some("システムに従う"),
        "theme.light" => Some("ライト"),
        "theme.dark" => Some("ダーク"),
        "host.title" => Some("このコンピューター"),
        "host.invite_qr" => Some("招待 QR コード"),
        _ => None,
    }
}

fn lookup_ko_kr(key: &str) -> Option<&'static str> {
    match key {
        "app.name" => Some("PiuLink"),
        "action.connect" => Some("연결"),
        "action.disconnect" => Some("연결 해제"),
        "action.cancel" => Some("취소"),
        "action.save" => Some("저장"),
        "action.close" => Some("닫기"),
        "action.copy" => Some("복사"),
        "action.refresh" => Some("새로고침"),
        "action.add_device" => Some("기기 추가"),
        "nav.devices" => Some("기기"),
        "nav.settings" => Some("설정"),
        "nav.about" => Some("정보"),
        "status.online" => Some("온라인"),
        "status.offline" => Some("오프라인"),
        "status.connecting" => Some("연결 중..."),
        "theme.system" => Some("시스템 설정"),
        "theme.light" => Some("라이트"),
        "theme.dark" => Some("다크"),
        "host.title" => Some("이 컴퓨터"),
        "host.invite_qr" => Some("초대 QR 코드"),
        _ => None,
    }
}

fn lookup_de_de(key: &str) -> Option<&'static str> {
    match key {
        "app.name" => Some("PiuLink"),
        "action.connect" => Some("Verbinden"),
        "action.disconnect" => Some("Trennen"),
        "action.cancel" => Some("Abbrechen"),
        "action.save" => Some("Speichern"),
        "action.close" => Some("Schließen"),
        "action.copy" => Some("Kopieren"),
        "action.refresh" => Some("Aktualisieren"),
        "action.add_device" => Some("Gerät hinzufügen"),
        "nav.devices" => Some("Geräte"),
        "nav.settings" => Some("Einstellungen"),
        "nav.about" => Some("Über"),
        "status.online" => Some("Online"),
        "status.offline" => Some("Offline"),
        "status.connecting" => Some("Verbinden..."),
        "theme.system" => Some("Systemstandard"),
        "theme.light" => Some("Hell"),
        "theme.dark" => Some("Dunkel"),
        "host.title" => Some("Dieser Computer"),
        "host.invite_qr" => Some("Einladungs-QR-Code"),
        _ => None,
    }
}

fn lookup_fr_fr(key: &str) -> Option<&'static str> {
    match key {
        "app.name" => Some("PiuLink"),
        "action.connect" => Some("Connecter"),
        "action.disconnect" => Some("Déconnecter"),
        "action.cancel" => Some("Annuler"),
        "action.save" => Some("Enregistrer"),
        "action.close" => Some("Fermer"),
        "action.copy" => Some("Copier"),
        "action.refresh" => Some("Actualiser"),
        "action.add_device" => Some("Ajouter un appareil"),
        "nav.devices" => Some("Appareils"),
        "nav.settings" => Some("Paramètres"),
        "nav.about" => Some("À propos"),
        "status.online" => Some("En ligne"),
        "status.offline" => Some("Hors ligne"),
        "status.connecting" => Some("Connexion..."),
        "theme.system" => Some("Suivre le système"),
        "theme.light" => Some("Clair"),
        "theme.dark" => Some("Sombre"),
        "host.title" => Some("Cet ordinateur"),
        "host.invite_qr" => Some("Code QR d'invitation"),
        _ => None,
    }
}

fn lookup_es_419(key: &str) -> Option<&'static str> {
    match key {
        "app.name" => Some("PiuLink"),
        "action.connect" => Some("Conectar"),
        "action.disconnect" => Some("Desconectar"),
        "action.cancel" => Some("Cancelar"),
        "action.save" => Some("Guardar"),
        "action.close" => Some("Cerrar"),
        "action.copy" => Some("Copiar"),
        "action.refresh" => Some("Actualizar"),
        "action.add_device" => Some("Agregar dispositivo"),
        "nav.devices" => Some("Dispositivos"),
        "nav.settings" => Some("Configuración"),
        "nav.about" => Some("Acerca de"),
        "status.online" => Some("En línea"),
        "status.offline" => Some("Sin conexión"),
        "status.connecting" => Some("Conectando..."),
        "theme.system" => Some("Seguir al sistema"),
        "theme.light" => Some("Claro"),
        "theme.dark" => Some("Oscuro"),
        "host.title" => Some("Esta computadora"),
        "host.invite_qr" => Some("Código QR de invitación"),
        _ => None,
    }
}

fn lookup_pt_br(key: &str) -> Option<&'static str> {
    match key {
        "app.name" => Some("PiuLink"),
        "action.connect" => Some("Conectar"),
        "action.disconnect" => Some("Desconectar"),
        "action.cancel" => Some("Cancelar"),
        "action.save" => Some("Salvar"),
        "action.close" => Some("Fechar"),
        "action.copy" => Some("Copiar"),
        "action.refresh" => Some("Atualizar"),
        "action.add_device" => Some("Adicionar dispositivo"),
        "nav.devices" => Some("Dispositivos"),
        "nav.settings" => Some("Configurações"),
        "nav.about" => Some("Sobre"),
        "status.online" => Some("Online"),
        "status.offline" => Some("Offline"),
        "status.connecting" => Some("Conectando..."),
        "theme.system" => Some("Seguir o sistema"),
        "theme.light" => Some("Claro"),
        "theme.dark" => Some("Escuro"),
        "host.title" => Some("Este computador"),
        "host.invite_qr" => Some("QR Code de convite"),
        _ => None,
    }
}

fn lookup_ru_ru(key: &str) -> Option<&'static str> {
    match key {
        "app.name" => Some("PiuLink"),
        "action.connect" => Some("Подключить"),
        "action.disconnect" => Some("Отключить"),
        "action.cancel" => Some("Отмена"),
        "action.save" => Some("Сохранить"),
        "action.close" => Some("Закрыть"),
        "action.copy" => Some("Копировать"),
        "action.refresh" => Some("Обновить"),
        "action.add_device" => Some("Добавить устройство"),
        "nav.devices" => Some("Устройства"),
        "nav.settings" => Some("Настройки"),
        "nav.about" => Some("О программе"),
        "status.online" => Some("В сети"),
        "status.offline" => Some("Не в сети"),
        "status.connecting" => Some("Подключение..."),
        "theme.system" => Some("Как в системе"),
        "theme.light" => Some("Светлая"),
        "theme.dark" => Some("Тёмная"),
        "host.title" => Some("Этот компьютер"),
        "host.invite_qr" => Some("QR-код приглашения"),
        _ => None,
    }
}

fn lookup_pl_pl(key: &str) -> Option<&'static str> {
    match key {
        "app.name" => Some("PiuLink"),
        "action.connect" => Some("Połącz"),
        "action.disconnect" => Some("Rozłącz"),
        "action.cancel" => Some("Anuluj"),
        "action.save" => Some("Zapisz"),
        "action.close" => Some("Zamknij"),
        "action.copy" => Some("Kopiuj"),
        "action.refresh" => Some("Odśwież"),
        "action.add_device" => Some("Dodaj urządzenie"),
        "nav.devices" => Some("Urządzenia"),
        "nav.settings" => Some("Ustawienia"),
        "nav.about" => Some("O aplikacji"),
        "status.online" => Some("Online"),
        "status.offline" => Some("Offline"),
        "status.connecting" => Some("Łączenie..."),
        "theme.system" => Some("Zgodnie z systemem"),
        "theme.light" => Some("Jasny"),
        "theme.dark" => Some("Ciemny"),
        "host.title" => Some("Ten komputer"),
        "host.invite_qr" => Some("Kod QR zaproszenia"),
        _ => None,
    }
}

fn lookup_tr_tr(key: &str) -> Option<&'static str> {
    match key {
        "app.name" => Some("PiuLink"),
        "action.connect" => Some("Bağlan"),
        "action.disconnect" => Some("Bağlantıyı Kes"),
        "action.cancel" => Some("İptal"),
        "action.save" => Some("Kaydet"),
        "action.close" => Some("Kapat"),
        "action.copy" => Some("Kopyala"),
        "action.refresh" => Some("Yenile"),
        "action.add_device" => Some("Cihaz Ekle"),
        "nav.devices" => Some("Cihazlar"),
        "nav.settings" => Some("Ayarlar"),
        "nav.about" => Some("Hakkında"),
        "status.online" => Some("Çevrimiçi"),
        "status.offline" => Some("Çevrimdışı"),
        "status.connecting" => Some("Bağlanıyor..."),
        "theme.system" => Some("Sistemi Takip Et"),
        "theme.light" => Some("Açık"),
        "theme.dark" => Some("Koyu"),
        "host.title" => Some("Bu Bilgisayar"),
        "host.invite_qr" => Some("Davet QR Kodu"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_languages_json_parses_expected_schema() {
        let cat = catalog();
        assert_eq!(cat.schema_version, 1);
        assert_eq!(cat.fallback, "en-US");
        assert_eq!(cat.system_option, "system");
        assert_eq!(cat.languages.len(), 12);
        assert!(cat.languages.iter().any(|l| l.code == "zh-CN" && l.name == "中文（简体）"));
        assert!(cat.languages.iter().any(|l| l.code == "en-US" && l.android == "en"));
        assert!(cat.languages.iter().any(|l| l.code == cat.fallback));
        let mut codes = std::collections::HashSet::new();
        for l in &cat.languages {
            assert!(!l.code.trim().is_empty());
            assert!(!l.android.trim().is_empty());
            assert!(!l.windows.trim().is_empty());
            assert!(!l.name.trim().is_empty());
            assert!(codes.insert(l.code.as_str()), "duplicate language code {}", l.code);
        }
    }

    #[test]
    fn resolve_language_handles_exact_android_prefix_and_fallback() {
        assert_eq!(resolve_language("zh-CN").code, "zh-CN");
        assert_eq!(resolve_language("zh_cn").code, "zh-CN");
        assert_eq!(resolve_language("ja").code, "ja-JP");
        assert_eq!(resolve_language("en").code, "en-US");
        assert_eq!(resolve_language("en-GB").code, "en-US");
        assert_eq!(resolve_language("zh-HK").code, "zh-TW");
        assert_eq!(resolve_language("zh-Hant-TW").code, "zh-TW");
        assert_eq!(resolve_language("es-ES").code, "es-419");
        assert_eq!(resolve_language("system").code, "en-US");
        assert_eq!(resolve_language("xx-UNKNOWN").code, "en-US");
    }

    #[test]
    fn translate_and_fallback_chain() {
        assert_eq!(translate("zh-CN", "action.connect"), "连接");
        assert_eq!(translate("zh-TW", "action.connect"), "連線");
        assert_eq!(translate("en-US", "action.connect"), "Connect");
        assert_eq!(translate("ja", "action.connect"), "接続");
        assert_eq!(translate("ja", "host.invite_qr"), "招待 QR コード");
        // Unknown locale falls back to en-US
        assert_eq!(translate("xx-YY", "nav.settings"), "Settings");
        // Unknown key returns key itself
        assert_eq!(translate("zh-CN", "nonexistent.key"), "nonexistent.key");

        let tr = Translator::new("zh_CN");
        assert_eq!(tr.language().code, "zh-CN");
        assert_eq!(tr.t("status.online"), "在线");
        assert_eq!(tr.t("missing.key"), "missing.key");
    }

    #[test]
    fn all_supported_locales_translate_all_canonical_keys() {
        let langs = supported_languages();
        assert_eq!(langs.len(), 12);
        assert_eq!(CANONICAL_KEYS.len(), 20);

        // Core keys that must never accidentally fall back to English in non-en-US locales.
        let core_non_english_keys = [
            "action.connect",
            "action.disconnect",
            "action.save",
            "action.close",
            "action.copy",
            "action.refresh",
            "action.add_device",
            "nav.devices",
            "nav.settings",
            "nav.about",
            "status.connecting",
            "theme.system",
            "theme.light",
            "theme.dark",
            "host.title",
            "host.invite_qr",
        ];

        for lang in langs {
            for &key in CANONICAL_KEYS {
                let exact = lookup_exact(&lang.code, key).unwrap_or_else(|| {
                    panic!("locale {} is missing exact translation for key {}", lang.code, key)
                });
                assert!(
                    !exact.trim().is_empty(),
                    "locale {} has empty translation for key {}",
                    lang.code,
                    key
                );
                assert_eq!(
                    translate(&lang.code, key),
                    exact,
                    "translate() mismatch for locale {} key {}",
                    lang.code,
                    key
                );
                if lang.code != "en-US" && core_non_english_keys.contains(&key) {
                    let en = lookup_en_us(key).expect("en-US must define canonical key");
                    assert_ne!(
                        exact, en,
                        "locale {} key {} unexpectedly matches en-US fallback ({})",
                        lang.code, key, en
                    );
                }
            }
        }
    }
}
