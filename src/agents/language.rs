//! UI string catalog, keyed by the project's target language.
//!
//! Every language file may override any key; missing keys fall back to the
//! English catalog, so a partial translation never renders an empty banner.
//! `th.json` carries the Thai banner wording (W3); generic codes inherit English.

use crate::model::TargetLanguage;
use serde::Deserialize;
use std::sync::LazyLock;

const EN: &str = include_str!("language/ui/en.json");
const DE: &str = include_str!("language/ui/de.json");
const FR: &str = include_str!("language/ui/fr.json");
const JA: &str = include_str!("language/ui/ja.json");
const ZH: &str = include_str!("language/ui/zh.json");
const KO: &str = include_str!("language/ui/ko.json");
const TH: &str = include_str!("language/ui/th.json");

/// One catalog file. Every field is optional so a partial file only
/// overrides what it actually translates.
#[derive(Default, Deserialize)]
struct Catalog {
    review_needed_tag: Option<String>,
    review_needed_detail: Option<String>,
}

/// A catalog merged over English: no optional fields remain.
struct Resolved {
    review_needed_tag: String,
    review_needed_detail: String,
}

impl Resolved {
    fn merge(base: &Catalog, over: &Catalog) -> Self {
        Self {
            review_needed_tag: over
                .review_needed_tag
                .clone()
                .or_else(|| base.review_needed_tag.clone())
                .unwrap_or_else(|| "REVIEW NEEDED".to_string()),
            review_needed_detail: over
                .review_needed_detail
                .clone()
                .or_else(|| base.review_needed_detail.clone())
                .unwrap_or_else(|| "needs manual review".to_string()),
        }
    }
}

fn parse(raw: &str) -> Catalog {
    serde_json::from_str(raw).unwrap_or_default()
}

static EN_CATALOG: LazyLock<Resolved> = LazyLock::new(|| Resolved::merge(&parse(EN), &parse(EN)));
static DE_CATALOG: LazyLock<Resolved> = LazyLock::new(|| Resolved::merge(&parse(EN), &parse(DE)));
static TH_CATALOG: LazyLock<Resolved> = LazyLock::new(|| Resolved::merge(&parse(EN), &parse(TH)));
static FR_CATALOG: LazyLock<Resolved> = LazyLock::new(|| Resolved::merge(&parse(EN), &parse(FR)));
static JA_CATALOG: LazyLock<Resolved> = LazyLock::new(|| Resolved::merge(&parse(EN), &parse(JA)));
static ZH_CATALOG: LazyLock<Resolved> = LazyLock::new(|| Resolved::merge(&parse(EN), &parse(ZH)));
static KO_CATALOG: LazyLock<Resolved> = LazyLock::new(|| Resolved::merge(&parse(EN), &parse(KO)));

fn resolved(lang: TargetLanguage) -> &'static Resolved {
    match lang {
        TargetLanguage::German => &DE_CATALOG,
        TargetLanguage::Thai => &TH_CATALOG,
        TargetLanguage::French => &FR_CATALOG,
        TargetLanguage::Japanese => &JA_CATALOG,
        TargetLanguage::Chinese => &ZH_CATALOG,
        TargetLanguage::Korean => &KO_CATALOG,
        _ => &EN_CATALOG,
    }
}

/// Banner tag for a review-needed chunk, e.g. `ÜBERPRÜFUNG ERFORDERLICH`.
pub fn review_needed_tag(lang: TargetLanguage) -> &'static str {
    &resolved(lang).review_needed_tag
}

/// Banner detail for a review-needed chunk; `{attempts}` is substituted.
pub fn review_needed_detail(lang: TargetLanguage, attempts: u32) -> String {
    resolved(lang)
        .review_needed_detail
        .replace("{attempts}", &attempts.to_string())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn german_catalog_overrides_english() {
        assert_eq!(
            review_needed_tag(TargetLanguage::German),
            "ÜBERPRÜFUNG ERFORDERLICH"
        );
        assert!(review_needed_detail(TargetLanguage::German, 3).contains("3 Versuchen"));
    }

    #[test]
    fn english_is_the_base_catalog() {
        assert_eq!(review_needed_tag(TargetLanguage::English), "REVIEW NEEDED");
        assert!(review_needed_detail(TargetLanguage::English, 2).contains("2 attempts"));
    }

    #[test]
    fn thai_catalog_speaks_thai() {
        // W3: the banner lands in the translated chapter (an artifact), so
        // Thai projects get the Thai banner instead of the English fallback.
        assert_eq!(review_needed_tag(TargetLanguage::Thai), "ต้องตรวจสอบ");
        assert!(review_needed_detail(TargetLanguage::Thai, 2).contains("2 ครั้ง"));
    }

    #[test]
    fn dedicated_catalogs_speak_their_language() {
        assert_eq!(
            review_needed_tag(TargetLanguage::French),
            "RÉVISION REQUISE"
        );
        assert!(review_needed_detail(TargetLanguage::French, 3).contains("3 tentatives"));
        assert_eq!(review_needed_tag(TargetLanguage::Japanese), "要確認");
        assert!(review_needed_detail(TargetLanguage::Japanese, 3).contains("3 回"));
        assert_eq!(review_needed_tag(TargetLanguage::Chinese), "需要复核");
        assert!(review_needed_detail(TargetLanguage::Chinese, 3).contains("3 次"));
        assert_eq!(review_needed_tag(TargetLanguage::Korean), "검토 필요");
        assert!(review_needed_detail(TargetLanguage::Korean, 3).contains("3회"));
    }

    #[test]
    fn generic_code_falls_back_to_english() {
        let es = TargetLanguage::new(crate::model::LanguageCode::new("es").unwrap());
        assert_eq!(review_needed_tag(es), "REVIEW NEEDED");
    }
}
