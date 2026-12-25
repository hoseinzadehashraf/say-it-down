//! Matches keyboard languages to tinyasr models. Codes are the ones the model files name.

/// How to recognise one keyboard language.
#[derive(Clone, Debug, PartialEq)]
pub struct Voice {
    /// The model file on the model host, without ".gz".
    pub file: &'static str,
    /// The language's code inside that file.
    pub code: &'static str,
    /// The language's name in English, such as "Persian".
    pub name: &'static str,
    /// The short label on the button, such as "FA".
    pub label: String,
    pub right_to_left: bool,
    /// Whether sentences are separated by a space.
    pub spaced: bool,
}

impl Voice {
    /// The name that also tells the two kinds of written Chinese apart.
    pub fn exact_name(&self) -> &'static str {
        exact_name(self.code, self.name)
    }

    /// Whether both are the same language, in the same script.
    pub fn is_same_language(&self, other: &Voice) -> bool {
        (self.file, self.code) == (other.file, other.code)
    }
}

fn exact_name(code: &str, name: &'static str) -> &'static str {
    match code {
        "zh-Hans" => "Chinese (simplified)",
        "zh-Hant" => "Chinese (traditional)",
        _ => name,
    }
}

/// A keyboard language as the system reports it.
#[derive(Clone, Debug, PartialEq)]
pub struct Language {
    /// BCP 47, such as "fa-IR" or "sr-Latn-RS".
    pub tag: String,
    /// The system's name for it, for languages without a model.
    pub name: String,
}

impl Language {
    pub fn new(tag: &str, name: &str) -> Language {
        Language { tag: tag.to_string(), name: name.to_string() }
    }

    pub fn primary(&self) -> &str {
        self.tag.split(['-', '_']).next().unwrap_or("")
    }

    pub fn label(&self) -> String {
        self.primary().to_uppercase()
    }

    /// The voice for this language, or None when tinyasr has no model for it.
    pub fn voice(&self) -> Option<Voice> {
        let primary = self.primary().to_lowercase();
        let tag = match self.tag.to_lowercase().replace('_', "-").as_str() {
            // Without a script or region: the usual script
            "az" => "az-latn".to_string(),
            "bs" | "bs-ba" => "bs-latn".to_string(),
            "ku" | "ckb" => "ku-arab".to_string(),
            "pa" => "pa-guru".to_string(),
            "sr" | "sr-rs" => "sr-cyrl".to_string(),
            "uz" | "uz-uz" => "uz-latn".to_string(),
            "yue" | "zh-yue" => "zh-hk".to_string(),
            other => other.to_string(),
        };
        // "zh-tw" first, then "zh"
        let mut part = tag.as_str();
        loop {
            if let Some(&(_, file, code, name)) = VOICES.iter().find(|v| v.0.eq_ignore_ascii_case(part)) {
                return Some(Voice {
                    file,
                    code,
                    name,
                    label: self.label(),
                    right_to_left: ["fa", "ar", "he", "ur", "ku", "ckb"].contains(&primary.as_str()),
                    spaced: !["zh", "yue", "ja", "th", "lo", "km", "my"].contains(&primary.as_str()),
                });
            }
            part = &part[..part.rfind('-')?];
        }
    }
}

/// The tag and the English name of every language with a model, by name.
pub fn all() -> Vec<(&'static str, String)> {
    let mut all: Vec<(&str, String)> = vec![];
    for (i, &(tag, file, code, name)) in VOICES.iter().enumerate() {
        if VOICES[..i].iter().any(|v| (v.1, v.2) == (file, code)) {
            continue; // another name for the same
        }
        all.push((tag, exact_name(code, name).to_string()));
    }
    all.sort_by(|a, b| a.1.cmp(&b.1));
    all
}

/// The places in `all()` of the languages that someone looks for, by any of their names or their code.
pub fn find(query: &str) -> Vec<usize> {
    let words = |text: &str| -> Vec<String> {
        text.to_lowercase().split(|c: char| c.is_whitespace() || "()-,".contains(c)).filter(|w| !w.is_empty()).map(String::from).collect()
    };
    let wanted = words(query);
    let mut found = vec![];
    for (i, (tag, name)) in all().iter().enumerate() {
        let code = tag.split('-').next().unwrap_or_default();
        let others = OTHER_NAMES.iter().find(|n| n.0 == *tag).map_or("", |n| n.1);
        let known = words(&format!("{name} {code} {others}"));
        if wanted.iter().all(|w| known.iter().any(|k| k.starts_with(w.as_str()))) {
            let by_name = wanted.first().is_none_or(|w| name.to_lowercase().starts_with(w.as_str()));
            found.push((!by_name, i));
        }
    }
    found.sort();
    found.into_iter().map(|(_, i)| i).collect()
}

/// What a language calls itself, and other names for it.
const OTHER_NAMES: &[(&str, &str)] = &[
    ("ru", "русский"),
    ("uk", "українська"),
    ("es", "español espanol castilian castellano"),
    ("it", "italiano"),
    ("pt", "português portugues brazilian"),
    ("fr", "français francais"),
    ("de", "deutsch"),
    ("fa", "فارسی فارسي farsi dari"),
    ("ar", "العربية عربي عربى"),
    ("he", "עברית"),
    ("ur", "اردو"),
    ("hi", "हिन्दी हिंदी"),
    ("mr", "मराठी"),
    ("bn", "বাংলা bengali"),
    ("gu", "ગુજરાતી"),
    ("pa-Guru", "ਪੰਜਾਬੀ panjabi"),
    ("si", "සිංහල sinhalese"),
    ("or", "ଓଡ଼ିଆ oriya"),
    ("as", "অসমীয়া"),
    ("ta", "தமிழ்"),
    ("te", "తెలుగు"),
    ("kn", "ಕನ್ನಡ"),
    ("ml", "മലയാളം"),
    ("zh", "中文 简体中文 汉语 普通话 mandarin"),
    ("zh-Hant", "中文 繁體中文 漢語 國語 mandarin taiwanese"),
    ("zh-HK", "粵語 粤语 廣東話 广东话 yue"),
    ("ja", "日本語 にほんご"),
    ("ko", "한국어"),
    ("vi", "tiếng việt viet"),
    ("th", "ไทย ภาษาไทย"),
    ("lo", "ລາວ ພາສາລາວ laotian"),
    ("km", "ខ្មែរ ភាសាខ្មែរ cambodian"),
    ("my", "မြန်မာ myanmar"),
    ("id", "bahasa indonesia"),
    ("ms", "bahasa melayu malaysian"),
    ("tr", "türkçe turkce"),
    ("az-Latn", "azərbaycan azeri"),
    ("pl", "polski"),
    ("cs", "čeština cestina"),
    ("sk", "slovenčina slovencina"),
    ("bg", "български"),
    ("sr-Cyrl", "српски cyrillic"),
    ("sr-Latn", "srpski"),
    ("hr", "hrvatski"),
    ("bs-Latn", "bosanski"),
    ("sl", "slovenščina slovenscina slovene"),
    ("mk", "македонски"),
    ("nl", "nederlands flemish vlaams"),
    ("sv", "svenska"),
    ("nb", "norsk bokmål bokmal"),
    ("nn", "norsk"),
    ("da", "dansk"),
    ("is", "íslenska islenska"),
    ("hu", "magyar"),
    ("fi", "suomi"),
    ("et", "eesti"),
    ("lt", "lietuvių lietuviu"),
    ("lv", "latviešu latviesu"),
    ("ro", "română romana moldovan"),
    ("sq", "shqip"),
    ("el", "ελληνικά ελληνικα"),
    ("be", "беларуская belarussian"),
    ("ka", "ქართული"),
    ("hy", "հայերեն"),
    ("kk", "қазақ"),
    ("ky", "кыргыз kirghiz"),
    ("uz-Latn", "oʻzbek o'zbek"),
    ("uz-Cyrl", "ўзбек"),
    ("tg", "тоҷикӣ"),
    ("tk", "türkmen"),
    ("tt", "татар"),
    ("ba", "башҡорт"),
    ("mn", "монгол"),
    ("am", "አማርኛ"),
    ("ku-Arab", "کوردی كوردی sorani"),
];

/// Keyboard language, model file, code in it, English name.
#[rustfmt::skip]
const VOICES: &[(&str, &str, &str, &str)] = &[
    ("en", "en-ru-uk.tzf", "en", "English"),
    ("ru", "en-ru-uk.tzf", "ru", "Russian"),
    ("uk", "en-ru-uk.tzf", "uk", "Ukrainian"),
    ("es", "en-es-it-pt.tzf", "es", "Spanish"),
    ("it", "en-es-it-pt.tzf", "it", "Italian"),
    ("pt", "en-es-it-pt.tzf", "pt", "Portuguese"),
    ("fr", "fr-de.tzf", "fr", "French"),
    ("de", "fr-de.tzf", "de", "German"),
    ("fa", "fa.tzf", "fa", "Persian"),
    ("ar", "ar.tzf", "ar", "Arabic"),
    ("he", "he.tzf", "he", "Hebrew"),
    ("ur", "hi-mr-ur.tzf", "ur", "Urdu"),
    ("hi", "hi-mr-ur.tzf", "hi", "Hindi"),
    ("mr", "hi-mr-ur.tzf", "mr", "Marathi"),
    ("bn", "bn.tzf", "bn", "Bangla"),
    ("gu", "gu-bn-pa-si-or-as.tzf", "gu", "Gujarati"),
    ("pa-Guru", "gu-bn-pa-si-or-as.tzf", "pa", "Punjabi"),
    ("pa-IN", "gu-bn-pa-si-or-as.tzf", "pa", "Punjabi"),
    ("si", "gu-bn-pa-si-or-as.tzf", "si", "Sinhala"),
    ("or", "gu-bn-pa-si-or-as.tzf", "or", "Odia"),
    ("as", "gu-bn-pa-si-or-as.tzf", "as", "Assamese"),
    ("ta", "ta-te-kn-ml.tzf", "ta", "Tamil"),
    ("te", "ta-te-kn-ml.tzf", "te", "Telugu"),
    ("kn", "ta-te-kn-ml.tzf", "kn", "Kannada"),
    ("ml", "ta-te-kn-ml.tzf", "ml", "Malayalam"),
    ("zh", "zh.tzf", "zh-Hans", "Chinese"),
    ("zh-Hant", "zh.tzf", "zh-Hant", "Chinese"),
    ("zh-TW", "zh.tzf", "zh-Hant", "Chinese"),
    ("zh-HK", "yue.tzf", "yue", "Cantonese"),
    ("zh-MO", "yue.tzf", "yue", "Cantonese"),
    ("ja", "ja.tzf", "ja", "Japanese"),
    ("ko", "ko.tzf", "ko", "Korean"),
    ("vi", "vi.tzf", "vi", "Vietnamese"),
    ("th", "th-lo.tzf", "th", "Thai"),
    ("lo", "th-lo.tzf", "lo", "Lao"),
    ("km", "en-km.tzf", "km", "Khmer"),
    ("my", "my.tzf", "my", "Burmese"),
    ("id", "id-ms.tzf", "id", "Indonesian"),
    ("ms", "id-ms.tzf", "ms", "Malay"),
    ("tr", "tr-az.tzf", "tr", "Turkish"),
    ("az-Latn", "tr-az.tzf", "az", "Azerbaijani"),
    ("pl", "pl-cs-sk.tzf", "pl", "Polish"),
    ("cs", "pl-cs-sk.tzf", "cs", "Czech"),
    ("sk", "pl-cs-sk.tzf", "sk", "Slovak"),
    ("bg", "bg-sr-hr-bs-sl-mk.tzf", "bg", "Bulgarian"),
    ("sr-Cyrl", "bg-sr-hr-bs-sl-mk.tzf", "sr", "Serbian"),
    ("sr-Latn", "bg-sr-hr-bs-sl-mk.tzf", "sr_latn", "Serbian (Latin)"),
    ("hr", "bg-sr-hr-bs-sl-mk.tzf", "hr", "Croatian"),
    ("bs-Latn", "bg-sr-hr-bs-sl-mk.tzf", "bs", "Bosnian"),
    ("sl", "bg-sr-hr-bs-sl-mk.tzf", "sl", "Slovenian"),
    ("mk", "bg-sr-hr-bs-sl-mk.tzf", "mk", "Macedonian"),
    ("nl", "nl-sv-no-da-is-af.tzf", "nl", "Dutch"),
    ("sv", "nl-sv-no-da-is-af.tzf", "sv", "Swedish"),
    ("nb", "nl-sv-no-da-is-af.tzf", "no-Bokmål", "Norwegian"),
    ("no", "nl-sv-no-da-is-af.tzf", "no-Bokmål", "Norwegian"),
    ("nn", "nl-sv-no-da-is-af.tzf", "no-Nynorsk", "Norwegian Nynorsk"),
    ("da", "nl-sv-no-da-is-af.tzf", "da", "Danish"),
    ("is", "nl-sv-no-da-is-af.tzf", "is", "Icelandic"),
    ("af", "nl-sv-no-da-is-af.tzf", "af", "Afrikaans"),
    ("hu", "hu-fi-et.tzf", "hu", "Hungarian"),
    ("fi", "hu-fi-et.tzf", "fi", "Finnish"),
    ("et", "hu-fi-et.tzf", "et", "Estonian"),
    ("lt", "lt-lv.tzf", "lt", "Lithuanian"),
    ("lv", "lt-lv.tzf", "lv", "Latvian"),
    ("ro", "ro-sq.tzf", "ro", "Romanian"),
    ("sq", "ro-sq.tzf", "sq", "Albanian"),
    ("el", "el.tzf", "el", "Greek"),
    ("be", "be.tzf", "be", "Belarusian"),
    ("ka", "ka-hy.tzf", "ka", "Georgian"),
    ("hy", "ka-hy.tzf", "hy", "Armenian"),
    ("kk", "kk-ky.tzf", "kk", "Kazakh"),
    ("ky", "kk-ky.tzf", "ky", "Kyrgyz"),
    ("uz-Latn", "uz.tzf", "uz-Latn", "Uzbek"),
    ("uz-Cyrl", "uz.tzf", "uz-Cyrl", "Uzbek (Cyrillic)"),
    ("tg", "tg.tzf", "tg", "Tajik"),
    ("tk", "tk.tzf", "tk", "Turkmen"),
    ("tt", "tt-ba.tzf", "tt", "Tatar"),
    ("ba", "tt-ba.tzf", "ba", "Bashkir"),
    ("mn", "mn.tzf", "mn", "Mongolian"),
    ("am", "am.tzf", "am", "Amharic"),
    ("ku-Arab", "ku.tzf", "ku-Sorani", "Kurdish"),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn voice(tag: &str) -> Option<(&'static str, &'static str)> {
        Language::new(tag, "").voice().map(|v| (v.file, v.code))
    }

    #[test]
    fn finds_the_model_of_a_keyboard_language() {
        for (tag, file, code) in [
            ("en-US", "en-ru-uk.tzf", "en"),
            ("en-GB", "en-ru-uk.tzf", "en"),
            ("en", "en-ru-uk.tzf", "en"),
            ("fa-IR", "fa.tzf", "fa"),
            ("ar-EG", "ar.tzf", "ar"),
            ("de-CH", "fr-de.tzf", "de"),
            ("zh-CN", "zh.tzf", "zh-Hans"),
            ("zh-Hans", "zh.tzf", "zh-Hans"),
            ("zh-TW", "zh.tzf", "zh-Hant"),
            ("zh-Hant", "zh.tzf", "zh-Hant"),
            ("zh-HK", "yue.tzf", "yue"),
            ("yue", "yue.tzf", "yue"),
            ("sr-Latn-RS", "bg-sr-hr-bs-sl-mk.tzf", "sr_latn"),
            ("sr-Cyrl-RS", "bg-sr-hr-bs-sl-mk.tzf", "sr"),
            ("sr", "bg-sr-hr-bs-sl-mk.tzf", "sr"),
            ("nb-NO", "nl-sv-no-da-is-af.tzf", "no-Bokmål"),
            ("pa-IN", "gu-bn-pa-si-or-as.tzf", "pa"),
            ("uz-Cyrl-UZ", "uz.tzf", "uz-Cyrl"),
            ("pt_BR", "en-es-it-pt.tzf", "pt"),
        ] {
            assert_eq!(voice(tag), Some((file, code)), "{tag}");
        }
    }

    #[test]
    fn has_no_voice_for_a_language_without_a_model() {
        // The Punjabi model writes Gurmukhi only
        for tag in ["sw-KE", "cy-GB", "pa-Arab-PK", "az-Cyrl-AZ", ""] {
            assert_eq!(voice(tag), None, "{tag}");
        }
    }

    #[test]
    fn lists_every_language_once() {
        let all = all();
        assert!(all.iter().all(|(tag, _)| Language::new(tag, "").voice().is_some()));
        assert!(all.windows(2).all(|w| w[0].1 < w[1].1), "{all:?}");
        assert!(all.contains(&("fa", "Persian".into())) && all.contains(&("zh-Hant", "Chinese (traditional)".into())));
    }

    #[test]
    fn finds_a_language_by_any_of_its_names() {
        let all = all();
        let names = |query: &str| find(query).into_iter().map(|i| all[i].1.as_str()).collect::<Vec<_>>();
        for query in ["Persian", "pers", " FARSI ", "fa", "فارسی"] {
            assert_eq!(names(query), ["Persian"], "{query}");
        }
        assert_eq!(names("chinese trad"), ["Chinese (traditional)"]);
        assert_eq!(names("latin"), ["Serbian (Latin)"]);
        assert_eq!(names("РУС"), ["Russian"]);
        // Those that begin with it come before those with another name that does
        assert_eq!(names("ma"), ["Macedonian", "Malay", "Malayalam", "Marathi", "Chinese (simplified)", "Chinese (traditional)", "Hungarian"]);
        assert!(names("klingon").is_empty());
        assert_eq!(find("  "), (0..all.len()).collect::<Vec<_>>());
        for (tag, _) in OTHER_NAMES {
            assert!(all.iter().any(|(t, _)| t == tag), "{tag}");
        }
    }

    #[test]
    fn describes_persian() {
        let v = Language::new("fa-IR", "").voice().unwrap();
        assert_eq!((v.name, v.label.as_str(), v.right_to_left, v.spaced), ("Persian", "FA", true, true));
        assert!(!Language::new("ja-JP", "").voice().unwrap().spaced);
    }
}
