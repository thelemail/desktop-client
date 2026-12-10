use gpui_kit::App;
use gpui_kit::base::apply_system_reduce_motion;
use thelemail_ui::theme::{SystemDisplay, Theme};

pub fn refresh(cx: &mut App) {
    let next = platform::read();
    if cx.try_global::<SystemDisplay>() != Some(&next) {
        Theme::set_display(next, cx);
    }
    apply_system_reduce_motion(cx);
}

#[cfg(target_os = "macos")]
mod platform {
    use objc2_app_kit::NSWorkspace;
    use thelemail_ui::theme::SystemDisplay;

    pub fn read() -> SystemDisplay {
        let workspace = NSWorkspace::sharedWorkspace();
        SystemDisplay {
            contrast: workspace.accessibilityDisplayShouldIncreaseContrast(),
            opaque: workspace.accessibilityDisplayShouldReduceTransparency(),
        }
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use thelemail_ui::theme::SystemDisplay;
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW};

    fn high_contrast() -> bool {
        let mut info = HIGHCONTRASTW {
            cbSize: size_of::<HIGHCONTRASTW>() as u32,
            dwFlags: 0,
            lpszDefaultScheme: std::ptr::null_mut(),
        };
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETHIGHCONTRAST,
                info.cbSize,
                (&mut info as *mut HIGHCONTRASTW).cast(),
                0,
            )
        };
        ok != 0 && info.dwFlags & HCF_HIGHCONTRASTON != 0
    }

    fn transparency() -> bool {
        let key: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"
            .encode_utf16()
            .chain([0])
            .collect();
        let name: Vec<u16> = "EnableTransparency".encode_utf16().chain([0]).collect();
        let mut value: u32 = 1;
        let mut size = size_of::<u32>() as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&mut value as *mut u32).cast(),
                &mut size,
            )
        };
        status != 0 || value != 0
    }

    pub fn read() -> SystemDisplay {
        SystemDisplay {
            contrast: high_contrast(),
            opaque: !transparency(),
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod platform {
    use thelemail_ui::theme::SystemDisplay;

    pub fn read() -> SystemDisplay {
        SystemDisplay::default()
    }
}
