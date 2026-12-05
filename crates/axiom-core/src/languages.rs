//! Report languages offered in language menus.

/// `(code, English name, LanguageTool can check it)`.
pub const LANGUAGES: &[(&str, &str, bool)] = &[
    ("en-US", "English (US)", true),
    ("en-GB", "English (UK)", true),
    ("de-DE", "German", true),
    ("de-AT", "German (Austria)", true),
    ("de-CH", "German (Switzerland)", true),
    ("fr-FR", "French", true),
    ("es-ES", "Spanish", true),
    ("it-IT", "Italian", true),
    ("pt-PT", "Portuguese", true),
    ("pt-BR", "Portuguese (Brazil)", true),
    ("nl-NL", "Dutch", true),
    ("pl-PL", "Polish", true),
    ("cs-CZ", "Czech", false),
    ("sk-SK", "Slovak", true),
    ("sl-SI", "Slovenian", true),
    ("hr-HR", "Croatian", false),
    ("hu-HU", "Hungarian", false),
    ("ro-RO", "Romanian", true),
    ("bg-BG", "Bulgarian", false),
    ("el-GR", "Greek", true),
    ("da-DK", "Danish", true),
    ("sv-SE", "Swedish", true),
    ("nb-NO", "Norwegian", false),
    ("fi-FI", "Finnish", false),
    ("et-EE", "Estonian", false),
    ("lt-LT", "Lithuanian", false),
    ("lv-LV", "Latvian", false),
    ("uk-UA", "Ukrainian", true),
    ("ru-RU", "Russian", true),
    ("tr-TR", "Turkish", false),
    ("ar-SA", "Arabic", true),
    ("he-IL", "Hebrew", false),
    ("ja-JP", "Japanese", true),
    ("zh-CN", "Chinese (Simplified)", true),
    ("ko-KR", "Korean", false),
];

pub fn is_known(code: &str) -> bool {
    LANGUAGES.iter().any(|(c, _, _)| *c == code)
}
