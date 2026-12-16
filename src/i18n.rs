//! Offline localization message catalog shared by CLI human output and desktop UI.
//!
//! Keeps commands, identifiers, JSON keys, and machine values stable in English while
//! providing offline translated setup, review-vs-approval, and recovery guidance with
//! guaranteed English fallback (never blank warnings) and Unicode bidi isolation for
//! technical tokens (paths, repository IDs, hashes, and byte counts).

use serde::Serialize;

#[path = "i18n_extra.rs"]
mod extra;

/// Unicode Left-to-Right Isolate (LRI) and Pop Directional Isolate (PDI).
const LRI: char = '\u{2066}';
const PDI: char = '\u{2069}';

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TextDirection {
    Ltr,
    Rtl,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslationStatus {
    Verified,
    Draft,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum LocaleId {
    En,
    Es,
    Fr,
    De,
    Pt,
    It,
    Ja,
    Ko,
    Zh,
    Uk,
    Ar,
    Haw,
    La,
    Nl,
    Pl,
    Sv,
    Nb,
    Da,
    Fi,
    Cs,
    Sk,
    Hu,
    Ro,
    Bg,
    Hr,
    Sr,
    El,
    Tr,
    Ru,
    He,
    Fa,
    Ur,
    Hi,
    Bn,
    Ta,
    Th,
    Vi,
    Id,
    Ms,
    Tl,
    Sw,
    Am,
    Yo,
    Zu,
    Ca,
    Eu,
    Ga,
    Cy,
    Mi,
    Eo,
}

impl LocaleId {
    pub const ALL: &[Self] = &[
        Self::En,
        Self::Es,
        Self::Fr,
        Self::De,
        Self::Pt,
        Self::It,
        Self::Ja,
        Self::Ko,
        Self::Zh,
        Self::Uk,
        Self::Ar,
        Self::Haw,
        Self::La,
        Self::Nl,
        Self::Pl,
        Self::Sv,
        Self::Nb,
        Self::Da,
        Self::Fi,
        Self::Cs,
        Self::Sk,
        Self::Hu,
        Self::Ro,
        Self::Bg,
        Self::Hr,
        Self::Sr,
        Self::El,
        Self::Tr,
        Self::Ru,
        Self::He,
        Self::Fa,
        Self::Ur,
        Self::Hi,
        Self::Bn,
        Self::Ta,
        Self::Th,
        Self::Vi,
        Self::Id,
        Self::Ms,
        Self::Tl,
        Self::Sw,
        Self::Am,
        Self::Yo,
        Self::Zu,
        Self::Ca,
        Self::Eu,
        Self::Ga,
        Self::Cy,
        Self::Mi,
        Self::Eo,
    ];

    pub fn tag(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Es => "es",
            Self::Fr => "fr",
            Self::De => "de",
            Self::Pt => "pt",
            Self::It => "it",
            Self::Ja => "ja",
            Self::Ko => "ko",
            Self::Zh => "zh",
            Self::Uk => "uk",
            Self::Ar => "ar",
            Self::Haw => "haw",
            Self::La => "la",
            other => extra::lookup(other).map_or("en", |e| e.tag),
        }
    }

    pub fn native_name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Es => "Español",
            Self::Fr => "Français",
            Self::De => "Deutsch",
            Self::Pt => "Português",
            Self::It => "Italiano",
            Self::Ja => "日本語",
            Self::Ko => "한국어",
            Self::Zh => "中文",
            Self::Uk => "Українська",
            Self::Ar => "العربية",
            Self::Haw => "ʻŌlelo Hawaiʻi",
            Self::La => "Latina",
            other => extra::lookup(other).map_or("English", |e| e.native_name),
        }
    }

    pub fn direction(self) -> TextDirection {
        match self {
            Self::Ar | Self::He | Self::Fa | Self::Ur => TextDirection::Rtl,
            _ => TextDirection::Ltr,
        }
    }

    pub fn status(self) -> TranslationStatus {
        match self {
            Self::En => TranslationStatus::Verified,
            _ => TranslationStatus::Draft,
        }
    }

    /// Parse a BCP-47 or POSIX locale string (for example `ar_SA.UTF-8`, `es-MX`, `haw`)
    /// into a supported catalog locale. Returns `None` for unknown or POSIX `C` locales.
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        // Strip POSIX encoding/modifier suffixes such as `.UTF-8` or `@euro`.
        let base = trimmed
            .split(['.', '@'])
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase()
            .replace('_', "-");
        let primary = base.split('-').next().unwrap_or("");
        match primary {
            "en" => Some(Self::En),
            "es" => Some(Self::Es),
            "fr" => Some(Self::Fr),
            "de" => Some(Self::De),
            "pt" => Some(Self::Pt),
            "it" => Some(Self::It),
            "ja" => Some(Self::Ja),
            "ko" => Some(Self::Ko),
            "zh" => Some(Self::Zh),
            "uk" => Some(Self::Uk),
            "ar" => Some(Self::Ar),
            "haw" => Some(Self::Haw),
            "la" => Some(Self::La),
            other => extra::parse_tag(other),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageKey {
    SetupPreviewHeading,
    SetupNoFilesModified,
    SetupConfirmRequired,
    ReviewNotApprovalWarning,
    ApprovalManualOnly,
    TransferNotAuthorized,
    RecoveryOfflineOnly,
    RecoveryMissingCatalogWarning,
    RecoveryNoGrantsRestored,
    RecoveryVerifyLocalNext,
    ReturnToEnglishHint,
}

impl MessageKey {
    pub const ALL: &[Self] = &[
        Self::SetupPreviewHeading,
        Self::SetupNoFilesModified,
        Self::SetupConfirmRequired,
        Self::ReviewNotApprovalWarning,
        Self::ApprovalManualOnly,
        Self::TransferNotAuthorized,
        Self::RecoveryOfflineOnly,
        Self::RecoveryMissingCatalogWarning,
        Self::RecoveryNoGrantsRestored,
        Self::RecoveryVerifyLocalNext,
        Self::ReturnToEnglishHint,
    ];
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LocaleResolution {
    pub locale: LocaleId,
    pub tag: &'static str,
    pub native_name: &'static str,
    pub direction: TextDirection,
    pub status: TranslationStatus,
    pub source: &'static str,
    pub fell_back_to_english: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LookupResult {
    pub text: &'static str,
    pub locale: LocaleId,
    pub fell_back_to_english: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LocaleSummary {
    pub tag: &'static str,
    pub native_name: &'static str,
    pub direction: TextDirection,
    pub status: TranslationStatus,
    pub translated_keys: usize,
    pub total_keys: usize,
    pub complete: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LocalizedMessageEntry {
    pub key: MessageKey,
    pub text: &'static str,
    pub locale: LocaleId,
    pub fell_back_to_english: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LanguageCatalogReport {
    pub schema_version: u32,
    pub active: LocaleResolution,
    pub messages: Vec<LocalizedMessageEntry>,
    pub locales: Vec<LocaleSummary>,
    pub network_contact: bool,
}

/// Build an offline report of the active locale, localized core notices, and all
/// compiled offline locales.
pub fn languages_report(explicit_override: Option<&str>) -> LanguageCatalogReport {
    let active = resolve_from_env(explicit_override);
    let messages = MessageKey::ALL
        .iter()
        .copied()
        .map(|key| {
            let res = lookup(active.locale, key);
            LocalizedMessageEntry {
                key,
                text: res.text,
                locale: res.locale,
                fell_back_to_english: res.fell_back_to_english,
            }
        })
        .collect();
    LanguageCatalogReport {
        schema_version: 1,
        active,
        messages,
        locales: catalog_report(),
        network_contact: false,
    }
}

/// Resolve the active locale from an explicit override, then an environment locale,
/// falling back cleanly to English (`en`).
pub fn resolve_locale(
    explicit_override: Option<&str>,
    env_locale: Option<&str>,
) -> LocaleResolution {
    if let Some(raw) = explicit_override
        && !raw.trim().is_empty()
    {
        if let Some(locale) = LocaleId::parse(raw) {
            return LocaleResolution {
                locale,
                tag: locale.tag(),
                native_name: locale.native_name(),
                direction: locale.direction(),
                status: locale.status(),
                source: "override",
                fell_back_to_english: false,
            };
        }
        return english_fallback("override_fallback");
    }
    if let Some(raw) = env_locale
        && !raw.trim().is_empty()
    {
        if let Some(locale) = LocaleId::parse(raw) {
            return LocaleResolution {
                locale,
                tag: locale.tag(),
                native_name: locale.native_name(),
                direction: locale.direction(),
                status: locale.status(),
                source: "system",
                fell_back_to_english: false,
            };
        }
        return english_fallback("system_fallback");
    }
    LocaleResolution {
        locale: LocaleId::En,
        tag: LocaleId::En.tag(),
        native_name: LocaleId::En.native_name(),
        direction: TextDirection::Ltr,
        status: TranslationStatus::Verified,
        source: "default",
        fell_back_to_english: false,
    }
}

/// Detect the system locale from standard environment variables (`MODELPREPPER_LANG`,
/// `LC_ALL`, `LC_MESSAGES`, `LANG`) without touching the network or disk.
pub fn resolve_from_env(explicit_override: Option<&str>) -> LocaleResolution {
    resolve_from_env_with(explicit_override, |var| std::env::var(var).ok())
}

fn resolve_from_env_with(
    explicit_override: Option<&str>,
    mut get_var: impl FnMut(&str) -> Option<String>,
) -> LocaleResolution {
    if let Some(raw) = explicit_override
        && !raw.trim().is_empty()
    {
        return resolve_locale(Some(raw), None);
    }
    if let Some(raw) = get_var("MODELPREPPER_LANG").filter(|v| !v.trim().is_empty()) {
        if let Some(locale) = LocaleId::parse(&raw) {
            return LocaleResolution {
                locale,
                tag: locale.tag(),
                native_name: locale.native_name(),
                direction: locale.direction(),
                status: locale.status(),
                source: "env_override",
                fell_back_to_english: false,
            };
        }
        return english_fallback("env_override_fallback");
    }
    let system = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|var| get_var(var).filter(|v| !v.trim().is_empty()));
    resolve_locale(None, system.as_deref())
}

fn english_fallback(source: &'static str) -> LocaleResolution {
    LocaleResolution {
        locale: LocaleId::En,
        tag: LocaleId::En.tag(),
        native_name: LocaleId::En.native_name(),
        direction: TextDirection::Ltr,
        status: TranslationStatus::Verified,
        source,
        fell_back_to_english: true,
    }
}

/// Look up a translated string for `key` in `locale`. Never returns blank text: any
/// missing or empty translation falls back to canonical English.
pub fn lookup(locale: LocaleId, key: MessageKey) -> LookupResult {
    lookup_with_raw(locale, key, raw_translation(locale, key))
}

fn lookup_with_raw(locale: LocaleId, key: MessageKey, raw: Option<&'static str>) -> LookupResult {
    if let Some(text) = raw
        && !text.trim().is_empty()
    {
        return LookupResult {
            text,
            locale,
            fell_back_to_english: false,
        };
    }
    LookupResult {
        text: english_text(key),
        locale: LocaleId::En,
        fell_back_to_english: locale != LocaleId::En,
    }
}

/// Strip hostile bidi control/override characters from an untrusted technical token
/// (repository ID, path, hash, or command) and wrap it in Unicode LRI..PDI isolates
/// when formatting inside an RTL locale.
pub fn isolate_token(locale: LocaleId, token: &str) -> String {
    let clean: String = token
        .chars()
        .filter(|&ch| !is_bidi_control(ch) && !ch.is_control())
        .collect();
    match locale.direction() {
        TextDirection::Rtl => format!("{LRI}{clean}{PDI}"),
        TextDirection::Ltr => clean,
    }
}

/// Combine a localized message with an isolated technical token (such as a repository ID,
/// filesystem path, or SHA-256 digest).
pub fn format_with_token(locale: LocaleId, key: MessageKey, token: &str) -> String {
    let msg = lookup(locale, key).text;
    let isolated = isolate_token(locale, token);
    format!("{msg}: {isolated}")
}

/// Return coverage summaries for every compiled offline locale.
pub fn catalog_report() -> Vec<LocaleSummary> {
    let total = MessageKey::ALL.len();
    LocaleId::ALL
        .iter()
        .copied()
        .map(|locale| {
            let translated = MessageKey::ALL
                .iter()
                .filter(|&&key| {
                    raw_translation(locale, key).is_some_and(|text| !text.trim().is_empty())
                })
                .count();
            LocaleSummary {
                tag: locale.tag(),
                native_name: locale.native_name(),
                direction: locale.direction(),
                status: locale.status(),
                translated_keys: translated,
                total_keys: total,
                complete: translated == total,
            }
        })
        .collect()
}

fn is_bidi_control(ch: char) -> bool {
    matches!(
        ch,
        '\u{061C}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
    )
}

fn english_text(key: MessageKey) -> &'static str {
    match key {
        MessageKey::SetupPreviewHeading => "Vault setup preview (offline)",
        MessageKey::SetupNoFilesModified => "No files or disks were modified.",
        MessageKey::SetupConfirmRequired => {
            "Re-run with the exact confirmation token to create the vault."
        }
        MessageKey::ReviewNotApprovalWarning => {
            "A source review does not approve or start a download."
        }
        MessageKey::ApprovalManualOnly => {
            "Transfers require an explicit manual approval per review."
        }
        MessageKey::TransferNotAuthorized => "Transfer not authorized.",
        MessageKey::RecoveryOfflineOnly => {
            "Recovery runs offline using local bundles or snapshots."
        }
        MessageKey::RecoveryMissingCatalogWarning => {
            "Catalog database is missing; rebuild from marked volumes or restore a verified snapshot."
        }
        MessageKey::RecoveryNoGrantsRestored => {
            "Rebuilding from bundles restores custody records only, never transfer grants or approvals."
        }
        MessageKey::RecoveryVerifyLocalNext => {
            "Verify local files against the saved review with verify-local before adoption."
        }
        MessageKey::ReturnToEnglishHint => {
            "Set MODELPREPPER_LANG=en at any time to return to English."
        }
    }
}

fn raw_translation(locale: LocaleId, key: MessageKey) -> Option<&'static str> {
    match locale {
        LocaleId::En => Some(english_text(key)),
        LocaleId::Es => Some(match key {
            MessageKey::SetupPreviewHeading => {
                "Vista previa de configuración del almacén (sin conexión)"
            }
            MessageKey::SetupNoFilesModified => "No se modificaron archivos ni discos.",
            MessageKey::SetupConfirmRequired => {
                "Vuelva a ejecutar con el token de confirmación exacto para crear el almacén."
            }
            MessageKey::ReviewNotApprovalWarning => {
                "Una revisión de fuente no aprueba ni inicia una descarga."
            }
            MessageKey::ApprovalManualOnly => {
                "Las transferencias requieren aprobación manual explícita por cada revisión."
            }
            MessageKey::TransferNotAuthorized => "Transferencia no autorizada.",
            MessageKey::RecoveryOfflineOnly => {
                "La recuperación se ejecuta sin conexión usando paquetes o copias locales."
            }
            MessageKey::RecoveryMissingCatalogWarning => {
                "Falta la base de datos del catálogo; reconstruya desde volúmenes marcados o restaure una copia verificada."
            }
            MessageKey::RecoveryNoGrantsRestored => {
                "Reconstruir desde paquetes restaura solo registros de custodia, nunca permisos ni aprobaciones."
            }
            MessageKey::RecoveryVerifyLocalNext => {
                "Verifique los archivos locales con verify-local antes de adoptarlos."
            }
            MessageKey::ReturnToEnglishHint => {
                "Configure MODELPREPPER_LANG=en en cualquier momento para volver a inglés."
            }
        }),
        LocaleId::Fr => Some(match key {
            MessageKey::SetupPreviewHeading => "Aperçu de configuration du coffre (hors ligne)",
            MessageKey::SetupNoFilesModified => "Aucun fichier ni disque n'a été modifié.",
            MessageKey::SetupConfirmRequired => {
                "Relancez avec le jeton de confirmation exact pour créer le coffre."
            }
            MessageKey::ReviewNotApprovalWarning => {
                "Une revue de source n'approuve ni ne lance aucun téléchargement."
            }
            MessageKey::ApprovalManualOnly => {
                "Les transferts exigent une approbation manuelle explicite par revue."
            }
            MessageKey::TransferNotAuthorized => "Transfert non autorisé.",
            MessageKey::RecoveryOfflineOnly => {
                "La récupération fonctionne hors ligne avec les paquets ou instantanés locaux."
            }
            MessageKey::RecoveryMissingCatalogWarning => {
                "La base du catalogue est absente ; reconstruisez depuis les volumes marqués ou restaurez un instantané vérifié."
            }
            MessageKey::RecoveryNoGrantsRestored => {
                "La reconstruction depuis les paquets restaure uniquement la garde, jamais les autorisations de transfert."
            }
            MessageKey::RecoveryVerifyLocalNext => {
                "Vérifiez les fichiers locaux avec verify-local avant l'adoption."
            }
            MessageKey::ReturnToEnglishHint => {
                "Définissez MODELPREPPER_LANG=en à tout moment pour revenir en anglais."
            }
        }),
        LocaleId::De => Some(match key {
            MessageKey::SetupPreviewHeading => "Vorschau der Tresor-Einrichtung (offline)",
            MessageKey::SetupNoFilesModified => {
                "Es wurden keine Dateien oder Datenträger verändert."
            }
            MessageKey::SetupConfirmRequired => {
                "Mit dem genauen Bestätigungstoken erneut ausführen, um den Tresor zu erstellen."
            }
            MessageKey::ReviewNotApprovalWarning => {
                "Eine Quellenprüfung genehmigt oder startet keinen Download."
            }
            MessageKey::ApprovalManualOnly => {
                "Übertragungen erfordern eine ausdrückliche manuelle Freigabe je Prüfung."
            }
            MessageKey::TransferNotAuthorized => "Übertragung nicht freigegeben.",
            MessageKey::RecoveryOfflineOnly => {
                "Die Wiederherstellung erfolgt offline über lokale Pakete oder Snapshots."
            }
            MessageKey::RecoveryMissingCatalogWarning => {
                "Katalogdatenbank fehlt; aus markierten Datenträgern neu aufbauen oder geprüften Snapshot wiederherstellen."
            }
            MessageKey::RecoveryNoGrantsRestored => {
                "Der Neuaufbau aus Paketen stellt nur Bestandsdaten her, niemals Freigaben oder Genehmigungen."
            }
            MessageKey::RecoveryVerifyLocalNext => {
                "Lokale Dateien vor der Übernahme mit verify-local prüfen."
            }
            MessageKey::ReturnToEnglishHint => {
                "Setzen Sie MODELPREPPER_LANG=en jederzeit, um zu Englisch zurückzukehren."
            }
        }),
        LocaleId::Pt => Some(match key {
            MessageKey::SetupPreviewHeading => {
                "Pré-visualização da configuração do cofre (offline)"
            }
            MessageKey::SetupNoFilesModified => "Nenhum arquivo ou disco foi modificado.",
            MessageKey::SetupConfirmRequired => {
                "Execute novamente com o token de confirmação exato para criar o cofre."
            }
            MessageKey::ReviewNotApprovalWarning => {
                "Uma revisão de fonte não aprova nem inicia um download."
            }
            MessageKey::ApprovalManualOnly => {
                "As transferências exigem aprovação manual explícita por revisão."
            }
            MessageKey::TransferNotAuthorized => "Transferência não autorizada.",
            MessageKey::RecoveryOfflineOnly => {
                "A recuperação funciona offline usando pacotes ou instantâneos locais."
            }
            MessageKey::RecoveryMissingCatalogWarning => {
                "O banco de dados do catálogo está ausente; reconstrua a partir dos volumes marcados ou restaure um instantâneo verificado."
            }
            MessageKey::RecoveryNoGrantsRestored => {
                "Reconstruir a partir de pacotes restaura apenas registros de custódia, nunca autorizações de transferência."
            }
            MessageKey::RecoveryVerifyLocalNext => {
                "Verifique os arquivos locais com verify-local antes da adoção."
            }
            MessageKey::ReturnToEnglishHint => {
                "Defina MODELPREPPER_LANG=en a qualquer momento para voltar ao inglês."
            }
        }),
        LocaleId::It => Some(match key {
            MessageKey::SetupPreviewHeading => "Anteprima configurazione del deposito (offline)",
            MessageKey::SetupNoFilesModified => "Nessun file o disco è stato modificato.",
            MessageKey::SetupConfirmRequired => {
                "Esegui di nuovo con il token di conferma esatto per creare il deposito."
            }
            MessageKey::ReviewNotApprovalWarning => {
                "Una revisione della fonte non approva né avvia alcun download."
            }
            MessageKey::ApprovalManualOnly => {
                "I trasferimenti richiedono un'approvazione manuale esplicita per ogni revisione."
            }
            MessageKey::TransferNotAuthorized => "Trasferimento non autorizzato.",
            MessageKey::RecoveryOfflineOnly => {
                "Il ripristino funziona offline tramite pacchetti o snapshot locali."
            }
            MessageKey::RecoveryMissingCatalogWarning => {
                "Database del catalogo mancante; ricostruisci dai volumi contrassegnati o ripristina uno snapshot verificato."
            }
            MessageKey::RecoveryNoGrantsRestored => {
                "La ricostruzione dai pacchetti ripristina solo i registri di custodia, mai le autorizzazioni di trasferimento."
            }
            MessageKey::RecoveryVerifyLocalNext => {
                "Verifica i file locali con verify-local prima dell'adozione."
            }
            MessageKey::ReturnToEnglishHint => {
                "Imposta MODELPREPPER_LANG=en in qualsiasi momento per tornare all'inglese."
            }
        }),
        LocaleId::Ko => Some(match key {
            MessageKey::SetupPreviewHeading => "보관함 설정 미리보기 (오프라인)",
            MessageKey::SetupNoFilesModified => "파일이나 디스크가 변경되지 않았습니다.",
            MessageKey::SetupConfirmRequired => {
                "보관함을 만들려면 정확한 확인 토큰으로 다시 실행하세요."
            }
            MessageKey::ReviewNotApprovalWarning => {
                "소스 검토만으로는 다운로드가 승인되거나 시작되지 않습니다."
            }
            MessageKey::ApprovalManualOnly => "전송에는 검토마다 명시적인 수동 승인이 필요합니다.",
            MessageKey::TransferNotAuthorized => "전송이 승인되지 않았습니다.",
            MessageKey::RecoveryOfflineOnly => {
                "복구는 로컬 번들 또는 스냅샷을 사용해 오프라인으로 실행됩니다."
            }
            MessageKey::RecoveryMissingCatalogWarning => {
                "카탈로그 데이터베이스가 없습니다. 표시된 볼륨에서 재구축하거나 검증된 스냅샷을 복원하세요."
            }
            MessageKey::RecoveryNoGrantsRestored => {
                "번들에서 재구축하면 보관 기록만 복원되며 전송 권한이나 승인은 복원되지 않습니다."
            }
            MessageKey::RecoveryVerifyLocalNext => {
                "가져오기 전에 verify-local로 로컬 파일을 검증하세요."
            }
            MessageKey::ReturnToEnglishHint => {
                "언제든지 MODELPREPPER_LANG=en을 설정하여 영어로 돌아갈 수 있습니다."
            }
        }),
        LocaleId::Zh => Some(match key {
            MessageKey::SetupPreviewHeading => "保管库设置预览（离线）",
            MessageKey::SetupNoFilesModified => "未修改任何文件或磁盘。",
            MessageKey::SetupConfirmRequired => "请使用准确的确认令牌重新运行以创建保管库。",
            MessageKey::ReviewNotApprovalWarning => "来源审查不会批准或启动下载。",
            MessageKey::ApprovalManualOnly => "每次传输都需要针对该审查进行明确的人工批准。",
            MessageKey::TransferNotAuthorized => "传输未获授权。",
            MessageKey::RecoveryOfflineOnly => "恢复使用本地包或快照在离线状态下运行。",
            MessageKey::RecoveryMissingCatalogWarning => {
                "目录数据库缺失；请从已标记卷重建或恢复经验证的快照。"
            }
            MessageKey::RecoveryNoGrantsRestored => {
                "从包重建仅恢复保管记录，不会恢复传输授权或批准。"
            }
            MessageKey::RecoveryVerifyLocalNext => "在纳管前请先使用 verify-local 验证本地文件。",
            MessageKey::ReturnToEnglishHint => "随时设置 MODELPREPPER_LANG=en 即可切换回英文。",
        }),
        LocaleId::Uk => Some(match key {
            MessageKey::SetupPreviewHeading => "Попередній перегляд налаштування сховища (офлайн)",
            MessageKey::SetupNoFilesModified => "Жодні файли чи диски не змінювалися.",
            MessageKey::SetupConfirmRequired => {
                "Запустіть повторно з точним токеном підтвердження, щоб створити сховище."
            }
            MessageKey::ReviewNotApprovalWarning => {
                "Перевірка джерела не схвалює та не запускає завантаження."
            }
            MessageKey::ApprovalManualOnly => {
                "Передачі потребують явного ручного схвалення для кожної перевірки."
            }
            MessageKey::TransferNotAuthorized => "Передачу не дозволено.",
            MessageKey::RecoveryOfflineOnly => {
                "Відновлення працює офлайн за допомогою локальних пакетів або знімків."
            }
            MessageKey::RecoveryMissingCatalogWarning => {
                "База каталогу відсутня; перебудуйте з позначених томів або відновіть перевірений знімок."
            }
            MessageKey::RecoveryNoGrantsRestored => {
                "Перебудова з пакетів відновлює лише записи зберігання, але ніколи не відновлює дозволи на передачу."
            }
            MessageKey::RecoveryVerifyLocalNext => {
                "Перевірте локальні файли за допомогою verify-local перед додаванням."
            }
            MessageKey::ReturnToEnglishHint => {
                "Встановіть MODELPREPPER_LANG=en у будь-який момент, щоб повернутися до англійської."
            }
        }),
        LocaleId::La => Some(match key {
            MessageKey::SetupPreviewHeading => "Praevisio institutionis scrinii (sine rete)",
            MessageKey::SetupNoFilesModified => "Nulli fasciculi aut disci mutati sunt.",
            MessageKey::SetupConfirmRequired => {
                "Iterum exsequere cum tessera confirmationis exacta ut scrinium crees."
            }
            MessageKey::ReviewNotApprovalWarning => {
                "Recognitio fontis nec approbat nec incipit transmissionem."
            }
            MessageKey::ApprovalManualOnly => {
                "Transmissiones approbationem manualem expressam pro quaque recognitione requirunt."
            }
            MessageKey::TransferNotAuthorized => "Transmissio non concessa.",
            MessageKey::RecoveryOfflineOnly => {
                "Recuperatio sine rete per fasciculos aut imagines locales operatur."
            }
            MessageKey::RecoveryMissingCatalogWarning => {
                "Basis catalogi deest; ex voluminibus signatis refice aut imaginem probatam restitue."
            }
            MessageKey::RecoveryNoGrantsRestored => {
                "Refectio ex fasciculis sola custodiae monumenta restituit, numquam concessiones transmissionis."
            }
            MessageKey::RecoveryVerifyLocalNext => {
                "Fasciculos locales cum verify-local ante adoptionem proba."
            }
            MessageKey::ReturnToEnglishHint => {
                "Pone MODELPREPPER_LANG=en quovis tempore ut ad linguam Anglicam redeas."
            }
        }),
        LocaleId::Ja => Some(match key {
            MessageKey::SetupPreviewHeading => "保管庫セットアップのプレビュー（オフライン）",
            MessageKey::SetupNoFilesModified => "ファイルやディスクは変更されていません。",
            MessageKey::SetupConfirmRequired => {
                "保管庫を作成するには、正確な確認トークンを付けて再実行してください。"
            }
            MessageKey::ReviewNotApprovalWarning => {
                "ソースレビューだけではダウンロードは承認・開始されません。"
            }
            MessageKey::ApprovalManualOnly => "転送にはレビューごとの明示的な手動承認が必要です。",
            MessageKey::TransferNotAuthorized => "転送は承認されていません。",
            MessageKey::RecoveryOfflineOnly => {
                "復元はローカルのバンドルまたはスナップショットを用いてオフラインで実行されます。"
            }
            MessageKey::RecoveryMissingCatalogWarning => {
                "カタログデータベースが見つかりません。マーク済みボリュームから再構築するか、検証済みスナップショットを復元してください。"
            }
            MessageKey::RecoveryNoGrantsRestored => {
                "バンドルからの再構築は保管記録のみを復元し、転送許可や承認は復元しません。"
            }
            MessageKey::RecoveryVerifyLocalNext => {
                "取り込む前に verify-local でローカルファイルを検証してください。"
            }
            MessageKey::ReturnToEnglishHint => {
                "英語に戻すにはいつでも MODELPREPPER_LANG=en を設定してください。"
            }
        }),
        LocaleId::Ar => Some(match key {
            MessageKey::SetupPreviewHeading => "معاينة إعداد الخزنة (دون اتصال)",
            MessageKey::SetupNoFilesModified => "لم يتم تعديل أي ملفات أو أقراص.",
            MessageKey::SetupConfirmRequired => {
                "أعد التشغيل باستخدام رمز التأكيد الدقيق لإنشاء الخزنة."
            }
            MessageKey::ReviewNotApprovalWarning => "مراجعة المصدر لا توافق على التنزيل ولا تبدأه.",
            MessageKey::ApprovalManualOnly => "تتطلب عمليات النقل موافقة يدوية صريحة لكل مراجعة.",
            MessageKey::TransferNotAuthorized => "النقل غير مصرح به.",
            MessageKey::RecoveryOfflineOnly => {
                "تعمل الاستعادة دون اتصال باستخدام الحزم أو اللقطات المحلية."
            }
            MessageKey::RecoveryMissingCatalogWarning => {
                "قاعدة بيانات الفهرس مفقودة؛ أعد البناء من الأقراص الموسومة أو استعد لقطة تم التحقق منها."
            }
            MessageKey::RecoveryNoGrantsRestored => {
                "إعادة البناء من الحزم تستعيد سجلات الحفظ فقط ولا تستعيد أذونات النقل أو الموافقات."
            }
            MessageKey::RecoveryVerifyLocalNext => {
                "تحقق من الملفات المحلية باستخدام verify-local قبل الاعتماد."
            }
            MessageKey::ReturnToEnglishHint => {
                "اضبط MODELPREPPER_LANG=en في أي وقت للعودة إلى الإنجليزية."
            }
        }),
        LocaleId::Haw => Some(match key {
            MessageKey::SetupPreviewHeading => "Nānā mua i ka hoʻonohonoho waihona (offline)",
            MessageKey::SetupNoFilesModified => "ʻAʻohe faila a pā i hoʻololi ʻia.",
            MessageKey::SetupConfirmRequired => {
                "E holo hou me ka hōʻailona hōʻoia pololei e hana i ka waihona."
            }
            MessageKey::ReviewNotApprovalWarning => {
                "ʻAʻole ʻae a hoʻomaka ka nānā kumu i ka hoʻoiho."
            }
            MessageKey::ApprovalManualOnly => {
                "Pono ka ʻae lima pololei no kēlā me kēia nānā ma mua o ka hoʻoili."
            }
            MessageKey::TransferNotAuthorized => "ʻAʻole i ʻae ʻia ka hoʻoili.",
            MessageKey::RecoveryOfflineOnly => {
                "Holo ka hoʻōla hou ma waho o ka pūnaewele me nā pūʻolo a kope kūloko."
            }
            MessageKey::RecoveryMissingCatalogWarning => {
                "Nalo ka waihona papa inoa; e kūkulu hou mai nā pā i kaha ʻia a i ʻole e hoʻihoʻi i kope i hōʻoia ʻia."
            }
            MessageKey::RecoveryNoGrantsRestored => {
                "Hoʻihoʻi ke kūkulu hou i nā moʻolelo mālama wale nō, ʻaʻole i nā palapala ʻae hoʻoili."
            }
            MessageKey::RecoveryVerifyLocalNext => {
                "E hōʻoia i nā faila kūloko me verify-local ma mua o ka hoʻokomo ʻana."
            }
            MessageKey::ReturnToEnglishHint => {
                "E hoʻonoho i MODELPREPPER_LANG=en i kēlā me kēia manawa e hoʻi i ka ʻōlelo Pelekānia."
            }
        }),
        other => extra::lookup(other).map(|pack| pack.messages[extra::message_index(key)]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_locale_has_non_blank_text_for_every_key() {
        let report = catalog_report();
        assert_eq!(report.len(), LocaleId::ALL.len());
        for summary in &report {
            assert!(summary.complete, "incomplete locale: {}", summary.tag);
            assert_eq!(summary.translated_keys, MessageKey::ALL.len());
        }
        for &locale in LocaleId::ALL {
            for &key in MessageKey::ALL {
                let res = lookup(locale, key);
                assert!(
                    !res.text.trim().is_empty(),
                    "blank text for {:?}/{:?}",
                    locale,
                    key
                );
                assert!(!res.fell_back_to_english);
            }
        }
    }

    #[test]
    fn locale_resolution_handles_overrides_posix_tags_and_english_fallback() {
        assert_eq!(LocaleId::parse("es_ES.UTF-8"), Some(LocaleId::Es));
        assert_eq!(LocaleId::parse("fr_FR@euro"), Some(LocaleId::Fr));
        assert_eq!(LocaleId::parse("de-AT"), Some(LocaleId::De));
        assert_eq!(LocaleId::parse("pt_BR.UTF-8"), Some(LocaleId::Pt));
        assert_eq!(LocaleId::parse("it_IT"), Some(LocaleId::It));
        assert_eq!(LocaleId::parse("ja_JP.UTF-8"), Some(LocaleId::Ja));
        assert_eq!(LocaleId::parse("ko_KR.UTF-8"), Some(LocaleId::Ko));
        assert_eq!(LocaleId::parse("zh-Hans"), Some(LocaleId::Zh));
        assert_eq!(LocaleId::parse("uk_UA.UTF-8"), Some(LocaleId::Uk));
        assert_eq!(LocaleId::parse("ar_SA.UTF-8"), Some(LocaleId::Ar));
        assert_eq!(LocaleId::parse("haw_US.UTF-8"), Some(LocaleId::Haw));
        assert_eq!(LocaleId::parse("la"), Some(LocaleId::La));
        assert_eq!(LocaleId::parse("C"), None);
        assert_eq!(LocaleId::parse(""), None);

        let report_ar = languages_report(Some("ar"));
        assert_eq!(report_ar.active.locale, LocaleId::Ar);
        assert_eq!(report_ar.locales.len(), 50);
        let rendered_ar = crate::present::render_languages(&report_ar);
        assert!(rendered_ar.contains("Offline languages (50 compiled)"));

        // Verify all 50 locales round-trip through parse(tag) and RTL scripts are marked RTL.
        for &loc in LocaleId::ALL {
            assert_eq!(LocaleId::parse(loc.tag()), Some(loc));
            assert!(!loc.native_name().trim().is_empty());
        }
        for rtl_loc in [LocaleId::Ar, LocaleId::He, LocaleId::Fa, LocaleId::Ur] {
            assert_eq!(rtl_loc.direction(), TextDirection::Rtl);
            let isolated = isolate_token(rtl_loc, "Qwen/Qwen2.5-0.5B-Instruct");
            assert!(isolated.starts_with(LRI) && isolated.ends_with(PDI));
        }
        assert!(rendered_ar.contains("rtl"));

        let report_en = languages_report(Some("en"));
        let rendered_en = crate::present::render_languages(&report_en);
        assert!(rendered_en.contains("verified"));

        let override_wins = resolve_locale(Some("haw"), Some("de_DE.UTF-8"));
        assert_eq!(override_wins.locale, LocaleId::Haw);
        assert_eq!(override_wins.source, "override");
        assert!(!override_wins.fell_back_to_english);

        let system = resolve_locale(None, Some("ar_EG.UTF-8"));
        assert_eq!(system.locale, LocaleId::Ar);
        assert_eq!(system.direction, TextDirection::Rtl);
        assert_eq!(system.source, "system");
        assert!(!system.fell_back_to_english);

        let unknown_override = resolve_locale(Some("tlh"), Some("es_ES.UTF-8"));
        assert_eq!(unknown_override.locale, LocaleId::En);
        assert_eq!(unknown_override.source, "override_fallback");
        assert!(unknown_override.fell_back_to_english);

        let unknown_env = resolve_locale(None, Some("POSIX"));
        assert_eq!(unknown_env.locale, LocaleId::En);
        assert_eq!(unknown_env.source, "system_fallback");
        assert!(unknown_env.fell_back_to_english);

        let default = resolve_locale(None, None);
        assert_eq!(default.locale, LocaleId::En);
        assert_eq!(default.source, "default");
        assert!(!default.fell_back_to_english);

        // Deterministic env precedence: explicit override > MODELPREPPER_LANG > LC_ALL > LC_MESSAGES > LANG.
        let env_override = resolve_from_env_with(None, |var| match var {
            "MODELPREPPER_LANG" => Some("haw".into()),
            "LC_ALL" => Some("fr_FR.UTF-8".into()),
            _ => None,
        });
        assert_eq!(env_override.locale, LocaleId::Haw);
        assert_eq!(env_override.source, "env_override");

        let env_bad = resolve_from_env_with(Some("  "), |var| match var {
            "MODELPREPPER_LANG" => Some("unknown_XX".into()),
            "LANG" => Some("de_DE.UTF-8".into()),
            _ => None,
        });
        assert_eq!(env_bad.locale, LocaleId::En);
        assert_eq!(env_bad.source, "env_override_fallback");
        assert!(env_bad.fell_back_to_english);

        let lc_msg = resolve_from_env_with(None, |var| match var {
            "LC_MESSAGES" => Some("ja_JP.UTF-8".into()),
            "LANG" => Some("es_ES.UTF-8".into()),
            _ => None,
        });
        assert_eq!(lc_msg.locale, LocaleId::Ja);
        assert_eq!(lc_msg.source, "system");

        // Fallback path never returns blank warnings.
        let fallback_none = lookup_with_raw(LocaleId::Ar, MessageKey::TransferNotAuthorized, None);
        assert_eq!(fallback_none.locale, LocaleId::En);
        assert!(fallback_none.fell_back_to_english);
        assert!(!fallback_none.text.trim().is_empty());

        let fallback_blank =
            lookup_with_raw(LocaleId::Es, MessageKey::TransferNotAuthorized, Some("   "));
        assert_eq!(fallback_blank.locale, LocaleId::En);
        assert!(fallback_blank.fell_back_to_english);

        // Smoke-check env resolution does not panic.
        let _ = resolve_from_env(Some("en"));
    }

    #[test]
    fn rtl_mixed_script_isolates_repo_id_and_strips_hostile_bidi_overrides() {
        let hostile_repo = "Qwen/\u{202E}tcurtsnI\u{2069}\u{2029}\u{2028}\u{202C}\u{061C}\x1b";
        let formatted_ar = format_with_token(
            LocaleId::Ar,
            MessageKey::ReviewNotApprovalWarning,
            hostile_repo,
        );
        // Must wrap the sanitized token in LRI..PDI for Arabic RTL display without isolate breakout.
        assert!(formatted_ar.contains("\u{2066}Qwen/tcurtsnI\u{2069}"));
        assert!(!formatted_ar.contains('\u{202E}'));
        assert!(!formatted_ar.contains('\u{2028}'));
        assert!(!formatted_ar.contains('\u{2029}'));
        assert!(!formatted_ar.contains('\u{061C}'));
        assert!(!formatted_ar.contains('\x1b'));

        // LTR strips hostile controls and bidi overrides without adding LRI/PDI wrappers.
        let formatted_en = format_with_token(
            LocaleId::En,
            MessageKey::ReviewNotApprovalWarning,
            hostile_repo,
        );
        assert!(formatted_en.ends_with(": Qwen/tcurtsnI"));
        assert!(!formatted_en.contains(LRI));
        assert!(!formatted_en.contains(PDI));
    }
}
