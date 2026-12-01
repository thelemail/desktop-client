use url::Url;

#[cfg(not(windows))]
pub const NOTIFICATION_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.Notifications-Settings.extension";
#[cfg(windows)]
pub const NOTIFICATION_SETTINGS_URL: &str = "ms-settings:notifications";

pub fn allowed_external(url: &str) -> Result<Url, String> {
    let parsed = Url::parse(url).map_err(|_| "not a url".to_owned())?;
    if parsed.as_str() == NOTIFICATION_SETTINGS_URL {
        return Ok(parsed);
    }
    match parsed.scheme() {
        "https" | "http" | "mailto" => Ok(parsed),
        other => Err(format!("refusing to open a {other} url")),
    }
}

pub fn open_external(url: &str) -> Result<(), String> {
    let url = allowed_external(url)?;
    platform::open(url.as_str())
}

#[cfg(target_os = "macos")]
mod platform {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSString, NSURL};

    pub fn open(url: &str) -> Result<(), String> {
        let url = NSURL::URLWithString(&NSString::from_str(url)).ok_or("not a url")?;
        if NSWorkspace::sharedWorkspace().openURL(&url) {
            Ok(())
        } else {
            Err("the system could not open the url".to_owned())
        }
    }
}

#[cfg(windows)]
mod platform {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;

    const SHOW_NORMAL: i32 = 1;

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn open(url: &str) -> Result<(), String> {
        let verb = wide("open");
        let target = wide(url);
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SHOW_NORMAL,
            )
        };
        if result as isize > 32 {
            Ok(())
        } else {
            Err(format!(
                "the system could not open the url ({})",
                result as isize
            ))
        }
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod platform {
    pub fn open(_url: &str) -> Result<(), String> {
        Err("opening urls is not supported here".to_owned())
    }
}

const MAX_NAME_BYTES: usize = 255;
const MAX_EXTENSION_BYTES: usize = 16;
const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn invisible(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{061C}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2069}'
            | '\u{FEFF}'
    )
}

fn refused(c: char) -> bool {
    matches!(c, '/' | '\\' | '\0')
        || c.is_control()
        || invisible(c)
        || (cfg!(windows) && matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|'))
}

fn truncated(name: &str) -> String {
    if name.len() <= MAX_NAME_BYTES {
        return name.to_owned();
    }
    let ext = match name.rfind('.') {
        Some(dot) if dot > 0 && name.len() - dot <= MAX_EXTENSION_BYTES + 1 => &name[dot..],
        _ => "",
    };
    let mut stem_end = MAX_NAME_BYTES - ext.len();
    while !name.is_char_boundary(stem_end) {
        stem_end -= 1;
    }
    format!("{}{ext}", name[..stem_end].trim_end())
}

pub fn safe_filename(raw: &str) -> String {
    let cleaned: String = raw.chars().filter(|c| !refused(*c)).collect();
    let trimmed = cleaned.trim().trim_start_matches('.');
    let trimmed = if cfg!(windows) {
        trimmed.trim_end_matches(['.', ' '])
    } else {
        trimmed
    };
    if trimmed.is_empty() {
        return "attachment".to_owned();
    }
    let stem = trimmed.split('.').next().unwrap_or_default().trim_end();
    let name = if cfg!(windows) && RESERVED.iter().any(|r| r.eq_ignore_ascii_case(stem)) {
        format!("_{trimmed}")
    } else {
        trimmed.to_owned()
    };
    truncated(&name)
}

pub fn save_marked(target: &std::path::Path, payload: &[u8]) -> Result<(), String> {
    mark::save(target, payload).map_err(|e| e.to_string())
}

mod mark;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_mail_and_the_settings_page_open_outside_the_app() {
        assert!(allowed_external("https://thelemail.com/help").is_ok());
        assert!(allowed_external("http://example.com/").is_ok());
        assert!(allowed_external("mailto:ada@calloway.thelemail.test").is_ok());
        assert!(allowed_external(NOTIFICATION_SETTINGS_URL).is_ok());
        for refused in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "x-apple.systempreferences:com.apple.preference.security",
            "ms-settings:windowsupdate",
            "smb://server/share",
            "not a url",
        ] {
            assert!(
                allowed_external(refused).is_err(),
                "{refused} must not open"
            );
        }
    }

    #[test]
    fn invisible_and_control_characters_never_reach_a_filename() {
        assert_eq!(safe_filename("invoice\u{202E}fdp.exe"), "invoicefdp.exe");
        assert_eq!(safe_filename("a\u{200B}b\u{2066}c\u{FEFF}.txt"), "abc.txt");
        assert_eq!(safe_filename("line\nbreak\t.txt"), "linebreak.txt");
        assert_eq!(safe_filename("\u{202E}"), "attachment");
    }

    #[test]
    fn long_names_are_cut_to_255_bytes_keeping_the_extension() {
        let long = format!("{}.pdf", "é".repeat(200));
        let got = safe_filename(&long);
        assert!(got.len() <= 255, "{}", got.len());
        assert!(got.ends_with("é.pdf"));

        let odd = format!("{}.{}", "a".repeat(300), "b".repeat(40));
        let got = safe_filename(&odd);
        assert_eq!(got.len(), 255);
        assert!(got.starts_with("aaa"));
    }

    #[cfg(windows)]
    #[test]
    fn device_names_are_never_saved_as_is() {
        assert_eq!(safe_filename("CON"), "_CON");
        assert_eq!(safe_filename("nul.txt"), "_nul.txt");
        assert_eq!(safe_filename("com1.tar.gz"), "_com1.tar.gz");
        assert_eq!(safe_filename("console.txt"), "console.txt");
    }

    #[cfg(windows)]
    #[test]
    fn characters_windows_refuses_in_a_filename_are_dropped() {
        assert_eq!(safe_filename("Q3: plan?.pdf"), "Q3 plan.pdf");
        assert_eq!(safe_filename("a<b>|c\"d*.txt"), "abcd.txt");
        assert_eq!(safe_filename("notes. . "), "notes");
        assert_eq!(safe_filename("::"), "attachment");
    }
}
