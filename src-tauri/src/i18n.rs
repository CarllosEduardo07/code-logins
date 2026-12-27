//! The words Rust itself puts on screen, in every language the app speaks.
//!
//! Most of the interface is translated by the frontend. This module covers
//! what never passes through it (the tray menu and its hover text, the
//! widget's native menu, the login window's title) and the few sentences the
//! backend hands over ready-made. Logs and `IpcError` details stay in English:
//! the first are for bug reports, and the frontend words the second by kind.
//!
//! Two shapes, both checked by the compiler: fixed words are fields of
//! [`Texts`], which every language has to fill in, and sentences with a value
//! in them are exhaustive `match`es over [`Lang`].
//!
//! Text that is stored or compared (a cached error, a cached reset time) is
//! kept in English and translated on its way to the screen, so changing the
//! language never leaves an old one behind on disk.

use crate::settings::Language;

/// A language the app has words for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lang {
    En,
    PtBr,
}

/// The fixed words. A field missing from one language does not compile.
pub struct Texts {
    // Tray menu and the widget's native menu.
    pub show_quota: &'static str,
    pub open_app: &'static str,
    pub settings: &'static str,
    pub use_tray_icon: &'static str,
    pub quit: &'static str,
    // An account's row in the tray menu, after its name.
    pub sign_in_again: &'static str,
    pub paid_per_use: &'static str,
    pub no_usage_yet: &'static str,
    // The tray icon's hover text.
    pub no_accounts: &'static str,
    pub switching: &'static str,
    /// Where Claude Code runs, on a system this app has no name for.
    pub native_environment: &'static str,
    /// Title of the terminal window a sign-in runs in. Goes inside a quoted
    /// `cmd.exe` argument, so plain letters and spaces only.
    pub login_window_title: &'static str,
}

const EN: Texts = Texts {
    show_quota: "Show what's left",
    open_app: "Open Code Logins",
    settings: "Settings",
    use_tray_icon: "Use the icon near the clock",
    quit: "Quit",
    sign_in_again: "sign in again",
    paid_per_use: "paid per use",
    no_usage_yet: "no usage data yet",
    no_accounts: "No accounts yet, click to add one",
    switching: "Switching account…",
    native_environment: "Native",
    login_window_title: "Add Claude account",
};

const PT_BR: Texts = Texts {
    show_quota: "Ver quanto resta",
    open_app: "Abrir Code Logins",
    settings: "Configurações",
    use_tray_icon: "Usar o ícone perto do relógio",
    quit: "Sair",
    sign_in_again: "entre novamente",
    paid_per_use: "pago por uso",
    no_usage_yet: "ainda sem dados de uso",
    no_accounts: "Nenhuma conta ainda, clique para adicionar",
    switching: "Trocando de conta…",
    native_environment: "Nativo",
    login_window_title: "Adicionar conta do Claude",
};

impl Lang {
    pub fn texts(self) -> &'static Texts {
        match self {
            Lang::En => &EN,
            Lang::PtBr => &PT_BR,
        }
    }

    /// `"72% used"` or `"28% left"`. `shown` is already the figure to print.
    pub fn percent(self, shown: f64, left: bool) -> String {
        match (self, left) {
            (Lang::En, false) => format!("{shown:.0}% used"),
            (Lang::En, true) => format!("{shown:.0}% left"),
            (Lang::PtBr, false) => format!("{shown:.0}% usado"),
            (Lang::PtBr, true) => format!("{shown:.0}% restante"),
        }
    }

    /// `"$1234.56"`, or `"1234.56 EUR"` for a currency with no symbol here.
    pub fn money(self, amount: f64, currency: &str) -> String {
        match (self, currency) {
            (Lang::En, "USD") => format!("${amount:.2}"),
            (Lang::En, _) => format!("{amount:.2} {currency}"),
            (Lang::PtBr, "USD") => format!("US$ {}", decimal_comma(amount)),
            (Lang::PtBr, "BRL") => format!("R$ {}", decimal_comma(amount)),
            (Lang::PtBr, _) => format!("{} {currency}", decimal_comma(amount)),
        }
    }

    /// `"$12.00 this month"`.
    pub fn spent_this_month(self, amount: f64, currency: &str) -> String {
        let money = self.money(amount, currency);
        match self {
            Lang::En => format!("{money} this month"),
            Lang::PtBr => format!("{money} este mês"),
        }
    }

    /// From a language tag or POSIX locale (`pt-BR`, `pt_BR.UTF-8`, `pt`): any
    /// Portuguese is Brazilian Portuguese, everything else English.
    pub fn from_tag(tag: &str) -> Self {
        let primary = tag.trim().split(['-', '_', '.', '@']).next().unwrap_or("");
        if primary.eq_ignore_ascii_case("pt") {
            Lang::PtBr
        } else {
            Lang::En
        }
    }
}

/// `1234.5` as `"1.234,50"`.
fn decimal_comma(amount: f64) -> String {
    let plain = format!("{amount:.2}");
    let (sign, digits) = match plain.strip_prefix('-') {
        Some(digits) => ("-", digits),
        None => ("", plain.as_str()),
    };
    let (whole, cents) = digits.split_once('.').unwrap_or((digits, "00"));
    let mut grouped = String::with_capacity(whole.len() + whole.len() / 3);
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index) % 3 == 0 {
            grouped.push('.');
        }
        grouped.push(digit);
    }
    format!("{sign}{grouped},{cents}")
}

// ---------------------------------------------------------------------------
// Which language
// ---------------------------------------------------------------------------

/// The language `setting` means. `system` is only asked when it decides.
pub fn resolve(setting: Language, system: impl FnOnce() -> Lang) -> Lang {
    match setting {
        Language::System => system(),
        Language::En => Lang::En,
        Language::PtBr => Lang::PtBr,
    }
}

/// The display language of Windows, which is also what the app's own pages see
/// as `navigator.language`. Not the regional format: that one is about dates
/// and money, and is often set apart from the language.
#[cfg(windows)]
fn system_lang() -> Lang {
    // SAFETY: takes no arguments and only returns a number.
    from_langid(unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() })
}

#[cfg(not(windows))]
fn system_lang() -> Lang {
    from_locale_vars(|name| std::env::var(name).ok())
}

/// A Windows `LANGID` keeps the language in its low ten bits and the country
/// above them.
#[cfg_attr(not(windows), allow(dead_code))]
fn from_langid(id: u16) -> Lang {
    const PRIMARY_LANGUAGE: u16 = 0x3ff;
    const PORTUGUESE: u16 = 0x16;
    if id & PRIMARY_LANGUAGE == PORTUGUESE {
        Lang::PtBr
    } else {
        Lang::En
    }
}

/// The first of the POSIX variables that is set wins, even if it says English.
#[cfg_attr(windows, allow(dead_code))]
fn from_locale_vars(var: impl Fn(&str) -> Option<String>) -> Lang {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(var)
        .find(|value| !value.trim().is_empty())
        .map_or(Lang::En, |value| Lang::from_tag(&value))
}

/// Make `setting` the language of everything shown from now on. Called by
/// `SettingsStore`, at startup and on every saved change.
pub fn set_language(setting: Language) {
    // Tests read the same on every machine, whatever language it runs in.
    let system: fn() -> Lang = if cfg!(test) { || Lang::En } else { system_lang };
    active::set(resolve(setting, system));
}

/// The language on screen now.
pub fn current() -> Lang {
    active::get()
}

#[cfg(not(test))]
mod active {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::Lang;

    static PORTUGUESE: AtomicBool = AtomicBool::new(false);

    pub fn set(lang: Lang) {
        PORTUGUESE.store(lang == Lang::PtBr, Ordering::Relaxed);
    }

    pub fn get() -> Lang {
        if PORTUGUESE.load(Ordering::Relaxed) {
            Lang::PtBr
        } else {
            Lang::En
        }
    }
}

/// One per thread, so a test in Portuguese cannot change the words another
/// test is checking at the same moment.
#[cfg(test)]
mod active {
    use std::cell::Cell;

    use super::Lang;

    thread_local! {
        static LANG: Cell<Lang> = const { Cell::new(Lang::En) };
    }

    pub fn set(lang: Lang) {
        LANG.set(lang);
    }

    pub fn get() -> Lang {
        LANG.get()
    }

    /// Puts English back when dropped: with one test thread, every test
    /// shares it.
    pub struct LangGuard(());

    impl LangGuard {
        pub fn set(lang: Lang) -> Self {
            set(lang);
            Self(())
        }
    }

    impl Drop for LangGuard {
        fn drop(&mut self) {
            set(Lang::En);
        }
    }
}

#[cfg(test)]
pub(crate) use active::LangGuard;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_is_asked_only_when_the_setting_says_so() {
        assert_eq!(resolve(Language::System, || Lang::PtBr), Lang::PtBr);
        assert_eq!(resolve(Language::System, || Lang::En), Lang::En);
        let unasked = || -> Lang { panic!("an explicit choice must not ask the system") };
        assert_eq!(resolve(Language::En, unasked), Lang::En);
        assert_eq!(resolve(Language::PtBr, unasked), Lang::PtBr);
    }

    #[test]
    fn any_portuguese_tag_is_portuguese_and_the_rest_is_english() {
        for tag in ["pt", "pt-BR", "pt-PT", "PT_br", "pt_BR.UTF-8", "pt@euro"] {
            assert_eq!(Lang::from_tag(tag), Lang::PtBr, "{tag}");
        }
        for tag in ["", "en-US", "es-ES", "C", "POSIX", "ptx", "C.UTF-8"] {
            assert_eq!(Lang::from_tag(tag), Lang::En, "{tag}");
        }
    }

    #[test]
    fn a_windows_language_id_is_read_by_its_language_not_its_country() {
        assert_eq!(from_langid(0x0416), Lang::PtBr, "pt-BR");
        assert_eq!(from_langid(0x0816), Lang::PtBr, "pt-PT");
        assert_eq!(from_langid(0x0409), Lang::En, "en-US");
        assert_eq!(from_langid(0x0c0a), Lang::En, "es-ES");
    }

    #[test]
    fn the_first_locale_variable_that_is_set_wins() {
        let with = |vars: &'static [(&str, &str)]| {
            from_locale_vars(move |name| {
                vars.iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value.to_string())
            })
        };
        assert_eq!(with(&[("LANG", "pt_BR.UTF-8")]), Lang::PtBr);
        assert_eq!(
            with(&[("LC_ALL", "en_US.UTF-8"), ("LANG", "pt_BR.UTF-8")]),
            Lang::En
        );
        assert_eq!(
            with(&[("LC_ALL", ""), ("LC_MESSAGES", "pt_BR"), ("LANG", "C")]),
            Lang::PtBr
        );
        assert_eq!(with(&[]), Lang::En);
    }

    #[test]
    fn asking_the_real_system_answers() {
        let lang = system_lang();
        assert!(matches!(lang, Lang::En | Lang::PtBr));
    }

    #[test]
    fn money_follows_each_languages_way_of_writing_it() {
        assert_eq!(Lang::En.money(1234.56, "USD"), "$1234.56");
        assert_eq!(Lang::En.money(3.0, "EUR"), "3.00 EUR");
        assert_eq!(Lang::PtBr.money(1234.56, "USD"), "US$ 1.234,56");
        assert_eq!(Lang::PtBr.money(3.0, "EUR"), "3,00 EUR");
        assert_eq!(Lang::PtBr.money(3.5, "BRL"), "R$ 3,50");
    }

    #[test]
    fn thousands_are_grouped_only_where_there_are_some() {
        for (amount, text) in [
            (0.0, "0,00"),
            (999.999, "1.000,00"),
            (999.0, "999,00"),
            (12_345.6, "12.345,60"),
            (1_234_567.0, "1.234.567,00"),
            (-1234.5, "-1.234,50"),
        ] {
            assert_eq!(decimal_comma(amount), text);
        }
    }

    #[test]
    fn every_template_reads_right_in_both_languages() {
        assert_eq!(Lang::En.percent(71.6, false), "72% used");
        assert_eq!(Lang::En.percent(28.0, true), "28% left");
        assert_eq!(Lang::PtBr.percent(71.6, false), "72% usado");
        assert_eq!(Lang::PtBr.percent(28.0, true), "28% restante");
        assert_eq!(Lang::En.spent_this_month(12.0, "USD"), "$12.00 this month");
        assert_eq!(
            Lang::PtBr.spent_this_month(12.0, "USD"),
            "US$ 12,00 este mês"
        );
    }

    #[test]
    fn the_login_window_title_is_safe_inside_a_quoted_cmd_argument() {
        for lang in [Lang::En, Lang::PtBr] {
            let title = lang.texts().login_window_title;
            assert!(
                title.chars().all(|c| c.is_ascii_alphabetic() || c == ' '),
                "{title}"
            );
        }
    }
}
