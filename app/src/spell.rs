use gpui_kit::App;

#[cfg(target_os = "macos")]
mod platform {
    use std::ops::Range;

    use objc2::rc::autoreleasepool;
    use objc2_app_kit::NSSpellChecker;
    use objc2_foundation::{NSRange, NSString};
    use thelemail_editor::spell::{best_match, utf8_range};

    pub struct Engine {
        available: Vec<String>,
    }

    impl Engine {
        pub fn new() -> Option<Self> {
            autoreleasepool(|_| {
                let available = NSSpellChecker::sharedSpellChecker()
                    .availableLanguages()
                    .iter()
                    .map(|tag| tag.to_string())
                    .collect();
                Some(Self { available })
            })
        }

        fn language(&self, tag: &str) -> Option<String> {
            best_match(tag, &self.available)
        }

        pub fn check(&mut self, text: &str, tag: &str) -> Vec<Range<usize>> {
            let Some(language) = self.language(tag) else {
                return Vec::new();
            };
            autoreleasepool(|_| {
                let checker = NSSpellChecker::sharedSpellChecker();
                let string = NSString::from_str(text);
                let language = NSString::from_str(&language);
                let len16 = string.length();
                let mut out = Vec::new();
                let mut start = 0;
                while start < len16 {
                    let found = unsafe {
                        checker.checkSpellingOfString_startingAt_language_wrap_inSpellDocumentWithTag_wordCount(
                            &string,
                            start as isize,
                            Some(&language),
                            false,
                            0,
                            std::ptr::null_mut(),
                        )
                    };
                    if found.length == 0 || found.location >= len16 {
                        break;
                    }
                    out.push(utf8_range(text, found.location, found.length));
                    start = found.location + found.length;
                }
                out
            })
        }

        pub fn suggest(&mut self, word: &str, tag: &str) -> Vec<String> {
            let Some(language) = self.language(tag) else {
                return Vec::new();
            };
            autoreleasepool(|_| {
                let string = NSString::from_str(word);
                NSSpellChecker::sharedSpellChecker()
                    .guessesForWordRange_inString_language_inSpellDocumentWithTag(
                        NSRange::new(0, string.length()),
                        &string,
                        Some(&NSString::from_str(&language)),
                        0,
                    )
                    .map(|list| list.iter().map(|guess| guess.to_string()).collect())
                    .unwrap_or_default()
            })
        }

        pub fn learn(&mut self, word: &str, _: &str) {
            autoreleasepool(|_| {
                NSSpellChecker::sharedSpellChecker().learnWord(&NSString::from_str(word));
            });
        }
    }
}

#[cfg(windows)]
mod platform {
    use std::collections::HashMap;
    use std::ops::Range;

    use thelemail_editor::spell::{best_match, utf8_range};
    use windows::Win32::Globalization::{
        CORRECTIVE_ACTION_GET_SUGGESTIONS, CORRECTIVE_ACTION_REPLACE, ISpellChecker,
        ISpellCheckerFactory, ISpellingError, SpellCheckerFactory,
    };
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, IEnumString,
    };
    use windows::core::{HSTRING, PWSTR};

    pub struct Engine {
        factory: ISpellCheckerFactory,
        available: Vec<String>,
        checkers: HashMap<String, ISpellChecker>,
    }

    fn strings(list: &IEnumString) -> Vec<String> {
        let mut out = Vec::new();
        loop {
            let mut item = [PWSTR::null()];
            let mut fetched = 0u32;
            let hr = unsafe { list.Next(&mut item, Some(&mut fetched)) };
            if hr.is_err() || fetched == 0 {
                break;
            }
            if let Ok(text) = unsafe { item[0].to_string() } {
                out.push(text);
            }
            unsafe { CoTaskMemFree(Some(item[0].0 as _)) };
        }
        out
    }

    impl Engine {
        pub fn new() -> Option<Self> {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let factory: ISpellCheckerFactory =
                    CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER).ok()?;
                let available = factory
                    .SupportedLanguages()
                    .map(|list| strings(&list))
                    .unwrap_or_default();
                Some(Self {
                    factory,
                    available,
                    checkers: HashMap::new(),
                })
            }
        }

        fn checker(&mut self, tag: &str) -> Option<ISpellChecker> {
            let language = best_match(tag, &self.available)?;
            if let Some(checker) = self.checkers.get(&language) {
                return Some(checker.clone());
            }
            let checker = unsafe {
                self.factory
                    .CreateSpellChecker(&HSTRING::from(language.as_str()))
                    .ok()?
            };
            self.checkers.insert(language, checker.clone());
            Some(checker)
        }

        pub fn check(&mut self, text: &str, tag: &str) -> Vec<Range<usize>> {
            let Some(checker) = self.checker(tag) else {
                return Vec::new();
            };
            let Ok(errors) = (unsafe { checker.Check(&HSTRING::from(text)) }) else {
                return Vec::new();
            };
            let mut out = Vec::new();
            loop {
                let mut error: Option<ISpellingError> = None;
                if unsafe { errors.Next(&mut error) }.is_err() {
                    break;
                }
                let Some(error) = error else {
                    break;
                };
                let (Ok(start), Ok(len), Ok(action)) =
                    (unsafe { (error.StartIndex(), error.Length(), error.CorrectiveAction()) })
                else {
                    continue;
                };
                if action == CORRECTIVE_ACTION_GET_SUGGESTIONS
                    || action == CORRECTIVE_ACTION_REPLACE
                {
                    out.push(utf8_range(text, start as usize, len as usize));
                }
            }
            out
        }

        pub fn suggest(&mut self, word: &str, tag: &str) -> Vec<String> {
            let Some(checker) = self.checker(tag) else {
                return Vec::new();
            };
            unsafe { checker.Suggest(&HSTRING::from(word)) }
                .map(|list| strings(&list))
                .unwrap_or_default()
        }

        pub fn learn(&mut self, word: &str, tag: &str) {
            if let Some(checker) = self.checker(tag) {
                let _ = unsafe { checker.Add(&HSTRING::from(word)) };
            }
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
mod native {
    use std::ops::Range;
    use std::sync::mpsc::{Sender, channel};

    use thelemail_ui::editor::SpellChecker;

    use super::platform::Engine;

    enum Job {
        Check(String, String, Sender<Vec<Range<usize>>>),
        Suggest(String, String, Sender<Vec<String>>),
        Learn(String, String),
    }

    pub struct Native {
        jobs: Sender<Job>,
    }

    impl Native {
        pub fn start() -> Option<Self> {
            let (jobs, queue) = channel::<Job>();
            std::thread::Builder::new()
                .name("spell".into())
                .spawn(move || {
                    let Some(mut engine) = Engine::new() else {
                        tracing::warn!("spell: the system spell checker is unavailable");
                        return;
                    };
                    for job in queue {
                        match job {
                            Job::Check(text, tag, reply) => {
                                let _ = reply.send(engine.check(&text, &tag));
                            }
                            Job::Suggest(word, tag, reply) => {
                                let _ = reply.send(engine.suggest(&word, &tag));
                            }
                            Job::Learn(word, tag) => engine.learn(&word, &tag),
                        }
                    }
                })
                .ok()?;
            Some(Self { jobs })
        }
    }

    impl SpellChecker for Native {
        fn check(&self, text: &str, language: &str) -> Vec<Range<usize>> {
            let (reply, answer) = channel();
            if self
                .jobs
                .send(Job::Check(text.to_owned(), language.to_owned(), reply))
                .is_err()
            {
                return Vec::new();
            }
            answer.recv().unwrap_or_default()
        }

        fn suggest(&self, word: &str, language: &str) -> Vec<String> {
            let (reply, answer) = channel();
            if self
                .jobs
                .send(Job::Suggest(word.to_owned(), language.to_owned(), reply))
                .is_err()
            {
                return Vec::new();
            }
            answer.recv().unwrap_or_default()
        }

        fn learn(&self, word: &str, language: &str) {
            let _ = self
                .jobs
                .send(Job::Learn(word.to_owned(), language.to_owned()));
        }
    }
}

pub fn init(cx: &mut App) {
    #[cfg(any(target_os = "macos", windows))]
    if let Some(native) = native::Native::start() {
        let preferred: Vec<String> = sys_locale::get_locales().collect();
        thelemail_ui::editor::set_spell_checker(cx, native, preferred);
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = cx;
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use thelemail_ui::editor::SpellChecker as _;

    use super::native::Native;

    #[test]
    #[ignore]
    fn the_system_checker_flags_and_suggests_in_every_app_language() {
        let native = Native::start().expect("spell worker");
        let cases = [
            ("en", "I will sned the report tomorrow.", "sned"),
            ("de", "Ich schicke den Berricht morgen.", "Berricht"),
            ("fr", "Je t'envoie le raport demain.", "raport"),
            ("pt-PT", "Envio-te o relatórrio amanhã.", "relatórrio"),
        ];
        for (tag, text, wrong) in cases {
            let found = native.check(text, tag);
            let words: Vec<&str> = found.iter().map(|r| &text[r.clone()]).collect();
            assert_eq!(words, vec![wrong], "{tag}");
            assert!(!native.suggest(wrong, tag).is_empty(), "{tag}");
        }
    }
}
