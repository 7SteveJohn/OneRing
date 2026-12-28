use std::mem::size_of;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ, REG_VALUE_TYPE,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CheckMenuItem, CreatePopupMenu, DestroyMenu, GetCursorPos, LoadIconW,
    PostMessageW, RegisterWindowMessageW, SetForegroundWindow, TrackPopupMenuEx, IDI_APPLICATION,
    MF_BYCOMMAND, MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, TPM_BOTTOMALIGN,
    TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_NULL,
};

const AUTOSTART_RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const AUTOSTART_VALUE_NAME: &str = "OneRing";
const TRAY_UID: u32 = 1;
const TRAY_TIP_NORMAL: &str = "OneRing 双层轮盘启动器";
const TRAY_TIP_PAUSED: &str = "OneRing（已暂停监听）";

pub const WM_ONERING_TRAY: u32 = WM_APP + 11;

pub const TRAY_CMD_OPEN_SETTINGS: usize = 2001;
pub const TRAY_CMD_TOGGLE_OVERLAY: usize = 2002;
pub const TRAY_CMD_AUTOSTART: usize = 2003;
pub const TRAY_CMD_QUIT: usize = 2004;
pub const TRAY_CMD_TOGGLE_PAUSE: usize = 2005;
pub const TRAY_CMD_TOGGLE_STACKY: usize = 2006;
pub const TRAY_CMD_CHECK_UPDATE: usize = 2007;

pub fn is_autostart_enabled() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        let subkey = HSTRING::from(AUTOSTART_RUN_SUBKEY);
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return false;
        }
        let val_name = HSTRING::from(AUTOSTART_VALUE_NAME);
        let mut val_type = REG_VALUE_TYPE::default();
        let mut size: u32 = 0;
        let exists = RegQueryValueExW(
            hkey,
            PCWSTR(val_name.as_ptr()),
            None,
            Some(&mut val_type),
            None,
            Some(&mut size),
        )
        .is_ok()
            && val_type == REG_SZ
            && size > 0;
        let _ = RegCloseKey(hkey);
        exists
    }
}

pub fn set_autostart_enabled(enabled: bool) -> Result<bool, String> {
    unsafe {
        let mut hkey = HKEY::default();
        let subkey = HSTRING::from(AUTOSTART_RUN_SUBKEY);
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_WRITE,
            &mut hkey,
        )
        .ok()
        .map_err(|e| format!("打开开机自启注册表项失败: {e}"))?;

        let val_name = HSTRING::from(AUTOSTART_VALUE_NAME);
        let result = if enabled {
            let exe =
                std::env::current_exe().map_err(|e| format!("获取当前程序路径失败: {e}"))?;
            let quoted = format!("\"{}\"", exe.to_string_lossy());
            let mut wide: Vec<u16> = quoted.encode_utf16().collect();
            wide.push(0);
            let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
            RegSetValueExW(hkey, PCWSTR(val_name.as_ptr()), 0, REG_SZ, Some(bytes))
                .ok()
                .map_err(|e| format!("写入开机自启项失败: {e}"))
        } else {
            let status = RegDeleteValueW(hkey, PCWSTR(val_name.as_ptr()));
            if status.is_ok() || status == ERROR_FILE_NOT_FOUND {
                Ok(())
            } else {
                Err(format!("删除开机自启项失败: {:?}", status))
            }
        };

        let _ = RegCloseKey(hkey);
        result?;
        Ok(enabled)
    }
}

pub struct TrayController {
    hwnd: HWND,
    added: bool,
    pub taskbar_created_msg: u32,
}

impl TrayController {
    pub fn create(hwnd: HWND) -> Result<Self, String> {
        let taskbar_created_msg = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        let mut ctl = Self {
            hwnd,
            added: false,
            taskbar_created_msg,
        };
        ctl.add_icon()?;
        Ok(ctl)
    }

    pub fn add_icon(&mut self) -> Result<(), String> {
        unsafe {
            let hinstance =
                GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW 失败: {e}"))?;
            let hicon = LoadIconW(hinstance, PCWSTR(1 as *const u16))
                .or_else(|_| LoadIconW(None, IDI_APPLICATION))
                .unwrap_or_default();

            let mut nid = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: TRAY_UID,
                uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
                uCallbackMessage: WM_ONERING_TRAY,
                hIcon: hicon,
                ..Default::default()
            };

            let wide: Vec<u16> = TRAY_TIP_NORMAL.encode_utf16().collect();
            let copy_len = wide.len().min(nid.szTip.len().saturating_sub(1));
            nid.szTip[..copy_len].copy_from_slice(&wide[..copy_len]);

            if !Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
                return Err("注册系统托盘图标失败".to_string());
            }
            self.added = true;
            Ok(())
        }
    }

    pub fn set_paused_tip(&self, paused: bool) {
        if !self.added {
            return;
        }
        unsafe {
            let mut nid = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: TRAY_UID,
                uFlags: NIF_TIP,
                ..Default::default()
            };
            let tip = if paused {
                TRAY_TIP_PAUSED
            } else {
                TRAY_TIP_NORMAL
            };
            let wide: Vec<u16> = tip.encode_utf16().collect();
            let copy_len = wide.len().min(nid.szTip.len().saturating_sub(1));
            nid.szTip[..copy_len].copy_from_slice(&wide[..copy_len]);
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn remove_icon(&mut self) {
        if !self.added {
            return;
        }
        unsafe {
            let nid = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: TRAY_UID,
                ..Default::default()
            };
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        }
        self.added = false;
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }
}

/// 独立的托盘右键菜单弹出函数：避免在 `TrackPopupMenuEx` 模态消息循环期间长期持有上层 `RefCell` 借用。
pub fn show_tray_context_menu(
    hwnd: HWND,
    paused: bool,
    stacky_mode: bool,
    stacky_available: bool,
) -> usize {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return 0;
        };
        let _ = AppendMenuW(menu, MF_STRING, TRAY_CMD_OPEN_SETTINGS, w!("打开设置"));
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            TRAY_CMD_TOGGLE_OVERLAY,
            w!("呼出 / 收起轮盘"),
        );
        let stacky_flags = if !stacky_mode && !stacky_available {
            MF_STRING | MF_GRAYED
        } else {
            MF_STRING
        };
        let stacky_label = if !stacky_mode && !stacky_available {
            w!("使用 Stacky 分类（未检测到）")
        } else {
            w!("使用 Stacky 分类")
        };
        let _ = AppendMenuW(menu, stacky_flags, TRAY_CMD_TOGGLE_STACKY, stacky_label);
        let _ = CheckMenuItem(
            menu,
            TRAY_CMD_TOGGLE_STACKY as u32,
            (MF_BYCOMMAND
                | if stacky_mode {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                })
            .0,
        );
        let _ = AppendMenuW(menu, MF_STRING, TRAY_CMD_TOGGLE_PAUSE, w!("暂停监听"));
        let _ = CheckMenuItem(
            menu,
            TRAY_CMD_TOGGLE_PAUSE as u32,
            (MF_BYCOMMAND
                | if paused {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                })
            .0,
        );
        let _ = AppendMenuW(menu, MF_STRING, TRAY_CMD_AUTOSTART, w!("开机自动启动"));
        let _ = CheckMenuItem(
            menu,
            TRAY_CMD_AUTOSTART as u32,
            (MF_BYCOMMAND
                | if is_autostart_enabled() {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                })
            .0,
        );
        let _ = AppendMenuW(menu, MF_STRING, TRAY_CMD_CHECK_UPDATE, w!("检查更新"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, TRAY_CMD_QUIT, w!("退出 OneRing"));

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenuEx(
            menu,
            (TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_LEFTALIGN | TPM_BOTTOMALIGN).0,
            pt.x,
            pt.y,
            hwnd,
            None,
        );
        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        cmd.0 as usize
    }
}

impl Drop for TrayController {
    fn drop(&mut self) {
        self.remove_icon();
    }
}
