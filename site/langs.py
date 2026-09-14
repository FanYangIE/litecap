# -*- coding: utf-8 -*-
"""Every language the site is published in.

The list mirrors `litecap_core::i18n::Language::ALL`, because a visitor who
reads the site in Polish should be able to run the app in Polish. `dir` is
"rtl" only for Arabic; the stylesheet flips on that attribute alone.

`path` is the URL segment. English lives at the root: it is the source text,
and the one every other version is checked against.
"""

LANGS = [
    # code       path        endonym            dir
    ("en",      "",         "English",          "ltr"),
    ("zh-Hans", "zh",       "简体中文",           "ltr"),
    ("zh-Hant", "zh-Hant",  "繁體中文",           "ltr"),
    ("ja",      "ja",       "日本語",             "ltr"),
    ("ko",      "ko",       "한국어",             "ltr"),
    ("es",      "es",       "Español",          "ltr"),
    ("fr",      "fr",       "Français",         "ltr"),
    ("de",      "de",       "Deutsch",          "ltr"),
    ("pt",      "pt",       "Português",        "ltr"),
    ("ru",      "ru",       "Русский",          "ltr"),
    ("it",      "it",       "Italiano",         "ltr"),
    ("nl",      "nl",       "Nederlands",       "ltr"),
    ("pl",      "pl",       "Polski",           "ltr"),
    ("tr",      "tr",       "Türkçe",           "ltr"),
    ("vi",      "vi",       "Tiếng Việt",       "ltr"),
    ("th",      "th",       "ไทย",               "ltr"),
    ("id",      "id",       "Bahasa Indonesia", "ltr"),
    ("hi",      "hi",       "हिन्दी",              "ltr"),
    ("ar",      "ar",       "العربية",            "rtl"),
]

# Languages whose long-form copy has not been checked by a native speaker.
# The page says so, in that language, rather than letting a reader discover it
# from an odd turn of phrase. English, Chinese and Japanese are not on the list
# because those were written rather than translated.
MACHINE_ASSISTED = {
    "ko", "es", "fr", "de", "pt", "ru", "it", "nl",
    "pl", "tr", "vi", "th", "id", "hi", "ar",
}

# Facebook's locale codes, which are not the same shape as BCP 47 and are the
# one place a language tag has to be written a second time.
OG_LOCALE = {
    "en": "en_US",    "zh-Hans": "zh_CN", "zh-Hant": "zh_TW", "ja": "ja_JP",
    "ko": "ko_KR",    "es": "es_ES",      "fr": "fr_FR",      "de": "de_DE",
    "pt": "pt_PT",    "ru": "ru_RU",      "it": "it_IT",      "nl": "nl_NL",
    "pl": "pl_PL",    "tr": "tr_TR",      "vi": "vi_VN",      "th": "th_TH",
    "id": "id_ID",    "hi": "hi_IN",      "ar": "ar_AR",
}
