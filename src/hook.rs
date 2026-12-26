use crate::config::{HotkeyBinding, TriggerConfig, TriggerKind};
use crate::polar::ScreenRect;
use crate::win32::windows::is_foreground_exempt;
use parking_lot::{Condvar, Mutex};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender, SyncSender};
use std::sync::OnceLock;
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEINPUT, VK_CONTROL, VK_ESCAPE, VK_LCONTROL, VK_LMENU, VK_LSHIFT,
    VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetCursorPos, GetMessageW, PeekMessageW, PostMessageW,
    PostThreadMessageW, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, KBDLLHOOKSTRUCT,
    MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_KEYUP,
    WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_QUIT,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
};

const INJECTED_MAGIC: usize = 0x4F4E_4552;
const XBUTTON1: u16 = 0x0001;
const XBUTTON2: u16 = 0x0002;
const LONG_PRESS_CANCEL_DIST_PX: i32 = 10;

const KIND_HOTKEY: u8 = 0;
const KIND_XBUTTON1: u8 = 1;
const KIND_XBUTTON2: u8 = 2;
const KIND_MIDDLE: u8 = 3;
const KIND_RIGHT_LONG_PRESS: u8 = 4;

const MOD_CTRL: u8 = 1 << 0;
const MOD_ALT: u8 = 1 << 1;
const MOD_SHIFT: u8 = 1 << 2;
const MOD_WIN: u8 = 1 << 3;

/// 全局退出快路径标志：低级钩子回调第一行优先检查，退出时零锁纳秒级透传，
/// 彻底避免退出期间触发 Windows `LowLevelHooksTimeout` 导致全局鼠标冻结。
static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
pub fn is_shutting_down() -> bool {
    SHUTTING_DOWN.load(Ordering::Acquire)
}

fn trigger_kind_to_u8(kind: &TriggerKind) -> u8 {
    match kind {
        TriggerKind::Hotkey => KIND_HOTKEY,
        TriggerKind::XButton1 => KIND_XBUTTON1,
        TriggerKind::XButton2 => KIND_XBUTTON2,
        TriggerKind::Middle => KIND_MIDDLE,
        TriggerKind::RightLongPress => KIND_RIGHT_LONG_PRESS,
    }
}

fn trigger_kind_from_u8(v: u8) -> TriggerKind {
    match v {
        KIND_XBUTTON1 => TriggerKind::XButton1,
        KIND_XBUTTON2 => TriggerKind::XButton2,
        KIND_MIDDLE => TriggerKind::Middle,
        KIND_RIGHT_LONG_PRESS => TriggerKind::RightLongPress,
        _ => TriggerKind::Hotkey,
    }
}

fn pack_hotkey_mods(b: &HotkeyBinding) -> u8 {
    let mut m = 0u8;
    if b.ctrl {
        m |= MOD_CTRL;
    }
    if b.alt {
        m |= MOD_ALT;
    }
    if b.shift {
        m |= MOD_SHIFT;
    }
    if b.win {
        m |= MOD_WIN;
    }
    m
}

fn hotkey_from_atomics(vk: u32, mods: u8) -> HotkeyBinding {
    HotkeyBinding {
        ctrl: (mods & MOD_CTRL) != 0,
        alt: (mods & MOD_ALT) != 0,
        shift: (mods & MOD_SHIFT) != 0,
        win: (mods & MOD_WIN) != 0,
        key_code: vk,
        display: String::new(),
    }
}

#[derive(Debug, Clone)]
pub enum HookEvent {
    TriggerDown { x: i32, y: i32 },
    TriggerUp,
    Wheel { delta: i32 },
    OutsideClick { x: i32, y: i32 },
    Cancel,
    EscapeSubmodal,
    BeginTypeToSearch { ch: char },
}

#[derive(Debug, Clone, Copy)]
enum InjectCmd {
    RightDown,
    RightUp,
    RightClick,
}

#[derive(Debug, Clone, Default)]
struct RightPressState {
    pending: bool,
    fired: bool,
    drag_forwarded: bool,
    generation: u64,
    start_x: i32,
    start_y: i32,
}

struct HookShared {
    config: Mutex<TriggerConfig>,
    trigger_kind: AtomicU8,
    hotkey_vk: AtomicU32,
    hotkey_mods: AtomicU8,
    click_outside_to_close: AtomicBool,
    tx: Mutex<Option<SyncSender<HookEvent>>>,
    inject_tx: Mutex<Option<Sender<InjectCmd>>>,
    paused: AtomicBool,
    overlay_visible: AtomicBool,
    overlay_modal_open: AtomicBool,
    type_to_search: AtomicBool,
    overlay_bounds: Mutex<Option<ScreenRect>>,
    notify_hwnd: AtomicIsize,
    notify_msg: AtomicU32,
    trigger_held: AtomicBool,
    hotkey_held: AtomicBool,
    hook_thread_id: AtomicU32,
    hooks_unhooked: AtomicBool,
    right_pending_fast: AtomicBool,
    right_state: Mutex<RightPressState>,
    right_cv: Condvar,
    right_timer_stop: AtomicBool,
    last_cursor_x: AtomicI32,
    last_cursor_y: AtomicI32,
    right_gen: AtomicU64,
}

fn shared() -> &'static HookShared {
    static SHARED: OnceLock<HookShared> = OnceLock::new();
    SHARED.get_or_init(|| {
        let default_cfg = TriggerConfig::default();
        let default_kind = trigger_kind_to_u8(&default_cfg.kind);
        let default_vk = default_cfg.hotkey.key_code;
        let default_mods = pack_hotkey_mods(&default_cfg.hotkey);
        let default_click_outside = default_cfg.click_outside_to_close;
        HookShared {
            config: Mutex::new(default_cfg),
            trigger_kind: AtomicU8::new(default_kind),
            hotkey_vk: AtomicU32::new(default_vk),
            hotkey_mods: AtomicU8::new(default_mods),
            click_outside_to_close: AtomicBool::new(default_click_outside),
            tx: Mutex::new(None),
            inject_tx: Mutex::new(None),
            paused: AtomicBool::new(false),
            overlay_visible: AtomicBool::new(false),
            overlay_modal_open: AtomicBool::new(false),
            type_to_search: AtomicBool::new(true),
            overlay_bounds: Mutex::new(None),
            notify_hwnd: AtomicIsize::new(0),
            notify_msg: AtomicU32::new(0),
            trigger_held: AtomicBool::new(false),
            hotkey_held: AtomicBool::new(false),
            hook_thread_id: AtomicU32::new(0),
            hooks_unhooked: AtomicBool::new(true),
            right_pending_fast: AtomicBool::new(false),
            right_state: Mutex::new(RightPressState::default()),
            right_cv: Condvar::new(),
            right_timer_stop: AtomicBool::new(false),
            last_cursor_x: AtomicI32::new(0),
            last_cursor_y: AtomicI32::new(0),
            right_gen: AtomicU64::new(0),
        }
    })
}

fn sync_config_atomics(st: &HookShared, cfg: &TriggerConfig) {
    st.trigger_kind
        .store(trigger_kind_to_u8(&cfg.kind), Ordering::Release);
    st.hotkey_vk
        .store(cfg.hotkey.key_code, Ordering::Release);
    st.hotkey_mods
        .store(pack_hotkey_mods(&cfg.hotkey), Ordering::Release);
    st.click_outside_to_close
        .store(cfg.click_outside_to_close, Ordering::Release);
}

#[derive(Default)]
struct HookHandles {
    hook_handle: Option<JoinHandle<()>>,
    timer_handle: Option<JoinHandle<()>>,
    inject_handle: Option<JoinHandle<()>>,
}

pub struct HookController {
    handles: Mutex<HookHandles>,
    stopped: AtomicBool,
}

impl HookController {
    pub fn start(initial_config: TriggerConfig) -> Result<(Self, Receiver<HookEvent>), String> {
        let st = shared();
        SHUTTING_DOWN.store(false, Ordering::Release);
        sync_config_atomics(st, &initial_config);
        *st.config.lock() = initial_config;
        st.paused.store(false, Ordering::Release);
        st.overlay_visible.store(false, Ordering::Release);
        st.overlay_modal_open.store(false, Ordering::Release);
        st.trigger_held.store(false, Ordering::Release);
        st.hotkey_held.store(false, Ordering::Release);
        st.right_pending_fast.store(false, Ordering::Release);
        st.right_timer_stop.store(false, Ordering::Release);
        st.hooks_unhooked.store(false, Ordering::Release);
        {
            let mut r = st.right_state.lock();
            *r = RightPressState::default();
        }

        let (tx, rx) = sync_channel::<HookEvent>(64);
        *st.tx.lock() = Some(tx);

        // 专用单线程无界顺序注入队列，避免右键拖拽取消时 DOWN/UP 乱序或因满队列丢弃导致卡键
        let (inject_tx, inject_rx) = channel::<InjectCmd>();
        *st.inject_tx.lock() = Some(inject_tx);
        let inject_handle = thread::Builder::new()
            .name("onering-hook-inject".to_string())
            .spawn(move || {
                while let Ok(cmd) = inject_rx.recv() {
                    // 退出阶段严禁注入任何悬空的鼠标按下事件（仅允许配对释放 RightUp）
                    if SHUTTING_DOWN.load(Ordering::Acquire) {
                        if matches!(cmd, InjectCmd::RightUp) {
                            inject_right_mouse(MOUSEEVENTF_RIGHTUP);
                        }
                        continue;
                    }
                    match cmd {
                        InjectCmd::RightDown => inject_right_mouse(MOUSEEVENTF_RIGHTDOWN),
                        InjectCmd::RightUp => inject_right_mouse(MOUSEEVENTF_RIGHTUP),
                        InjectCmd::RightClick => inject_right_click(),
                    }
                }
            })
            .map_err(|e| format!("启动右键注入线程失败: {e}"))?;

        // 长按右键计时线程（使用 Condvar 阻塞，零 CPU 空转）
        let timer_handle = thread::Builder::new()
            .name("onering-hook-timer".to_string())
            .spawn(right_long_press_worker)
            .map_err(|e| format!("启动右键长按计时线程失败: {e}"))?;

        let (ready_tx, ready_rx) = sync_channel::<Result<(), String>>(1);
        let hook_handle = thread::Builder::new()
            .name("onering-ll-hook".to_string())
            .spawn(move || unsafe {
                let mut msg = MSG::default();
                // 预先强制建立本线程消息队列，避免极速退出时 PostThreadMessageW(WM_QUIT) 丢失
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);

                let tid = GetCurrentThreadId();
                shared().hook_thread_id.store(tid, Ordering::Release);

                let mouse_hook = match SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook_proc), None, 0) {
                    Ok(h) => h,
                    Err(e) => {
                        shared().hook_thread_id.store(0, Ordering::Release);
                        shared().hooks_unhooked.store(true, Ordering::Release);
                        let _ = ready_tx.send(Err(format!("注册低级鼠标钩子失败: {e}")));
                        return;
                    }
                };

                let kbd_hook = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook_proc), None, 0) {
                    Ok(h) => h,
                    Err(e) => {
                        let _ = UnhookWindowsHookEx(mouse_hook);
                        shared().hook_thread_id.store(0, Ordering::Release);
                        shared().hooks_unhooked.store(true, Ordering::Release);
                        let _ = ready_tx.send(Err(format!("注册低级键盘钩子失败: {e}")));
                        return;
                    }
                };

                let _ = ready_tx.send(Ok(()));

                while !SHUTTING_DOWN.load(Ordering::Acquire) {
                    let gm = GetMessageW(&mut msg, None, 0, 0);
                    if gm.0 <= 0 {
                        break;
                    }
                    if SHUTTING_DOWN.load(Ordering::Acquire) {
                        break;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                let _ = UnhookWindowsHookEx(mouse_hook);
                let _ = UnhookWindowsHookEx(kbd_hook);
                shared().hook_thread_id.store(0, Ordering::Release);
                shared().hooks_unhooked.store(true, Ordering::Release);
            })
            .map_err(|e| format!("启动钩子线程失败: {e}"))?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok((
                Self {
                    handles: Mutex::new(HookHandles {
                        hook_handle: Some(hook_handle),
                        timer_handle: Some(timer_handle),
                        inject_handle: Some(inject_handle),
                    }),
                    stopped: AtomicBool::new(false),
                },
                rx,
            )),
            Ok(Err(e)) => {
                SHUTTING_DOWN.store(true, Ordering::Release);
                st.right_timer_stop.store(true, Ordering::Release);
                st.right_cv.notify_all();
                let _ = timer_handle.join();
                let _ = hook_handle.join();
                *st.inject_tx.lock() = None;
                let _ = inject_handle.join();
                Err(e)
            }
            Err(e) => {
                SHUTTING_DOWN.store(true, Ordering::Release);
                st.right_timer_stop.store(true, Ordering::Release);
                st.right_cv.notify_all();
                let _ = timer_handle.join();
                let _ = hook_handle.join();
                *st.inject_tx.lock() = None;
                let _ = inject_handle.join();
                Err(format!("等待钩子线程就绪失败: {e}"))
            }
        }
    }

    pub fn update_config(&self, cfg: TriggerConfig) {
        let st = shared();
        sync_config_atomics(st, &cfg);
        *st.config.lock() = cfg;
        reset_hold_states(st);
    }

    pub fn is_paused(&self) -> bool {
        shared().paused.load(Ordering::Acquire)
    }

    pub fn set_paused(&self, paused: bool) {
        let st = shared();
        st.paused.store(paused, Ordering::Release);
        if paused {
            reset_hold_states(st);
        }
    }

    pub fn set_overlay_visible(&self, visible: bool) {
        // 不在此处清零 trigger_held / hotkey_held：若用户按 Esc 取消轮盘，
        // 仍需在后续物理按键抬起时吞掉 UP 事件，防止漏传给底层浏览器触发后退/前进。
        let st = shared();
        st.overlay_visible.store(visible, Ordering::Release);
        if !visible {
            st.overlay_modal_open.store(false, Ordering::Release);
        }
    }

    pub fn set_overlay_modal_open(&self, open: bool) {
        shared().overlay_modal_open.store(open, Ordering::Release);
    }

    pub fn set_type_to_search(&self, enabled: bool) {
        shared().type_to_search.store(enabled, Ordering::Release);
    }

    pub fn set_overlay_bounds(&self, rect: Option<ScreenRect>) {
        *shared().overlay_bounds.lock() = rect;
    }

    pub fn set_notify_window(&self, hwnd: isize, msg: u32) {
        let st = shared();
        st.notify_hwnd.store(hwnd, Ordering::Release);
        st.notify_msg.store(msg, Ordering::Release);
    }

    /// 幂等、零死锁地立即停止并卸载低级钩子：
    /// 1. 先置 `SHUTTING_DOWN = true`，钩子回调立即零锁透传；
    /// 2. 清理按住状态且绝不注入悬空按下事件；
    /// 3. 发送 `WM_QUIT` 唤醒钩子线程执行 `UnhookWindowsHookEx` 并同步等待其真正卸载完成。
    pub fn stop(&self) {
        SHUTTING_DOWN.store(true, Ordering::Release);
        let st = shared();
        st.notify_hwnd.store(0, Ordering::Release);
        st.notify_msg.store(0, Ordering::Release);

        if self.stopped.swap(true, Ordering::AcqRel) {
            return;
        }

        // 先停止长按计时器，避免其唤醒后继续触发事件
        st.right_timer_stop.store(true, Ordering::Release);
        reset_hold_states_for_shutdown(st);

        // 先取出句柄并立刻释放 handles 锁，杜绝任何持锁 join 死锁
        let taken = {
            let mut h = self.handles.lock();
            HookHandles {
                hook_handle: h.hook_handle.take(),
                timer_handle: h.timer_handle.take(),
                inject_handle: h.inject_handle.take(),
            }
        };

        // 通知钩子线程退出消息循环并立即执行 UnhookWindowsHookEx
        let self_tid = unsafe { GetCurrentThreadId() };
        for _ in 0..8 {
            let tid = st.hook_thread_id.load(Ordering::Acquire);
            if tid == 0 || tid == self_tid {
                break;
            }
            let posted = unsafe { PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0)).is_ok() };
            if posted {
                break;
            }
            thread::yield_now();
        }

        if let Some(h) = taken.hook_handle {
            if st.hook_thread_id.load(Ordering::Acquire) != self_tid {
                let _ = h.join();
            }
        }
        if let Some(h) = taken.timer_handle {
            let _ = h.join();
        }
        *st.inject_tx.lock() = None;
        if let Some(h) = taken.inject_handle {
            let _ = h.join();
        }
        *st.tx.lock() = None;
    }
}

impl Drop for HookController {
    fn drop(&mut self) {
        self.stop();
    }
}

fn emit_event(ev: HookEvent) {
    if SHUTTING_DOWN.load(Ordering::Acquire) {
        return;
    }
    let st = shared();
    let sent = if let Some(guard) = st.tx.try_lock() {
        guard.as_ref().is_some_and(|tx| tx.try_send(ev).is_ok())
    } else {
        false
    };
    if sent && !SHUTTING_DOWN.load(Ordering::Acquire) {
        let hwnd = st.notify_hwnd.load(Ordering::Acquire);
        let msg = st.notify_msg.load(Ordering::Acquire);
        if hwnd != 0 && msg != 0 {
            unsafe {
                let _ = PostMessageW(HWND(hwnd as *mut c_void), msg, WPARAM(0), LPARAM(0));
            }
        }
    }
}

fn reset_hold_states(st: &HookShared) {
    st.trigger_held.store(false, Ordering::Release);
    st.hotkey_held.store(false, Ordering::Release);
    st.right_pending_fast.store(false, Ordering::Release);
    let need_release_right = {
        let mut r = st.right_state.lock();
        let drag = r.drag_forwarded;
        r.pending = false;
        r.fired = false;
        r.drag_forwarded = false;
        st.right_cv.notify_all();
        drag
    };
    if need_release_right {
        enqueue_inject_on(st, InjectCmd::RightUp);
    }
}

/// 退出路径专用状态清理：绝不注入任何悬空的鼠标按下事件（`RightDown`/`RightClick`），
/// 仅当此前已显式向系统注入未配对的 `RightDown` 时才补发一次 `RightUp` 解除右键卡住。
fn reset_hold_states_for_shutdown(st: &HookShared) {
    reset_hold_states(st);
}

fn enqueue_inject_on(st: &HookShared, cmd: InjectCmd) {
    // 退出阶段禁止任何按下/点击类注入进入队列
    if SHUTTING_DOWN.load(Ordering::Acquire) && !matches!(cmd, InjectCmd::RightUp) {
        return;
    }
    if let Some(guard) = st.inject_tx.try_lock() {
        if let Some(tx) = guard.as_ref() {
            let _ = tx.send(cmd);
        }
    }
}

fn current_cursor_or_fallback(st: &HookShared) -> (i32, i32) {
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_ok() {
            st.last_cursor_x.store(pt.x, Ordering::Relaxed);
            st.last_cursor_y.store(pt.y, Ordering::Relaxed);
            (pt.x, pt.y)
        } else {
            (
                st.last_cursor_x.load(Ordering::Relaxed),
                st.last_cursor_y.load(Ordering::Relaxed),
            )
        }
    }
}

fn enqueue_inject(cmd: InjectCmd) {
    enqueue_inject_on(shared(), cmd);
}

fn right_long_press_worker() {
    let st = shared();
    loop {
        let mut guard = st.right_state.lock();
        if st.right_timer_stop.load(Ordering::Acquire) || SHUTTING_DOWN.load(Ordering::Acquire) {
            return;
        }
        if !guard.pending || guard.fired {
            st.right_cv.wait(&mut guard);
            continue;
        }

        let current_gen = guard.generation;
        let x = guard.start_x;
        let y = guard.start_y;
        let wait_ms = st.config.lock().long_press_ms.clamp(150, 800) as u64;
        let timeout_res = st
            .right_cv
            .wait_for(&mut guard, Duration::from_millis(wait_ms));

        if st.right_timer_stop.load(Ordering::Acquire) || SHUTTING_DOWN.load(Ordering::Acquire) {
            return;
        }

        if timeout_res.timed_out()
            && guard.pending
            && !guard.fired
            && guard.generation == current_gen
        {
            guard.fired = true;
            st.right_pending_fast.store(false, Ordering::Release);
            st.trigger_held.store(true, Ordering::Release);
            drop(guard);
            emit_event(HookEvent::TriggerDown { x, y });
        }
    }
}

fn inject_right_mouse(flags: windows::Win32::UI::Input::KeyboardAndMouse::MOUSE_EVENT_FLAGS) {
    unsafe {
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dwFlags: flags,
                    dwExtraInfo: INJECTED_MAGIC,
                    ..Default::default()
                },
            },
        };
        SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
    }
}

fn inject_right_click() {
    inject_right_mouse(MOUSEEVENTF_RIGHTDOWN);
    inject_right_mouse(MOUSEEVENTF_RIGHTUP);
}

fn is_modifier_down(vk_left: u16, vk_right: u16, vk_generic: u16) -> bool {
    unsafe {
        (GetAsyncKeyState(vk_left as i32) as u16 & 0x8000) != 0
            || (GetAsyncKeyState(vk_right as i32) as u16 & 0x8000) != 0
            || (GetAsyncKeyState(vk_generic as i32) as u16 & 0x8000) != 0
    }
}

pub fn match_hotkey_with_mods(
    binding: &HotkeyBinding,
    vk_code: u32,
    ctrl_down: bool,
    alt_down: bool,
    shift_down: bool,
    win_down: bool,
) -> bool {
    if vk_code != binding.key_code {
        return false;
    }
    ctrl_down == binding.ctrl
        && alt_down == binding.alt
        && shift_down == binding.shift
        && win_down == binding.win
}

fn is_hotkey_match(binding: &HotkeyBinding, vk_code: u32) -> bool {
    if vk_code != binding.key_code {
        return false;
    }
    let ctrl_down = is_modifier_down(VK_LCONTROL.0, VK_RCONTROL.0, VK_CONTROL.0);
    let alt_down = is_modifier_down(VK_LMENU.0, VK_RMENU.0, VK_MENU.0);
    let shift_down = is_modifier_down(VK_LSHIFT.0, VK_RSHIFT.0, VK_SHIFT.0);
    let win_down = unsafe {
        (GetAsyncKeyState(VK_LWIN.0 as i32) as u16 & 0x8000) != 0
            || (GetAsyncKeyState(VK_RWIN.0 as i32) as u16 & 0x8000) != 0
    };

    match_hotkey_with_mods(binding, vk_code, ctrl_down, alt_down, shift_down, win_down)
}

fn should_exempt_now_nonblocking(st: &HookShared, overlay_visible: bool) -> bool {
    if overlay_visible {
        return false;
    }
    let Some(snapshot) = st.config.try_lock().map(|c| {
        (
            c.exempt_mode.clone(),
            c.exempt_list.clone(),
            c.exempt_fullscreen,
        )
    }) else {
        // 锁正被配置更新或退出流程占用时绝不阻塞低级钩子，直接保守放行
        return true;
    };
    is_foreground_exempt(&snapshot.0, &snapshot.1, snapshot.2)
}

pub fn should_intercept_wheel(
    overlay_visible: bool,
    bounds: Option<ScreenRect>,
    x: i32,
    y: i32,
) -> bool {
    if !overlay_visible {
        return false;
    }
    bounds.is_some_and(|r| x >= r.left && x <= r.right && y >= r.top && y <= r.bottom)
}

#[inline]
pub fn should_emit_outside_click(
    overlay_visible: bool,
    overlay_modal_open: bool,
    click_outside_to_close: bool,
) -> bool {
    overlay_visible && !overlay_modal_open && click_outside_to_close
}

/// 纯函数：判断按键是否属于「轮盘展开时直接打字呼出文件检索」的合法首字符（A-Z / 0-9，且未按 Ctrl/Alt/Win）。
#[inline]
pub fn classify_type_to_search_char(
    vk_code: u32,
    ctrl_down: bool,
    alt_down: bool,
    shift_down: bool,
    win_down: bool,
) -> Option<char> {
    if ctrl_down || alt_down || win_down {
        return None;
    }
    match vk_code {
        0x41..=0x5A => {
            let offset = (vk_code - 0x41) as u8;
            let base = if shift_down { b'A' } else { b'a' };
            Some((base + offset) as char)
        }
        0x30..=0x39 if !shift_down => {
            let offset = (vk_code - 0x30) as u8;
            Some((b'0' + offset) as char)
        }
        _ => None,
    }
}

unsafe extern "system" fn mouse_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if SHUTTING_DOWN.load(Ordering::Acquire) {
        return CallNextHookEx(None, code, wparam, lparam);
    }
    if code < 0 {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
    if info.dwExtraInfo == INJECTED_MAGIC {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let st = shared();
    st.last_cursor_x.store(info.pt.x, Ordering::Relaxed);
    st.last_cursor_y.store(info.pt.y, Ordering::Relaxed);

    if st.paused.load(Ordering::Acquire) {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let msg = wparam.0 as u32;
    let overlay_visible = st.overlay_visible.load(Ordering::Acquire);
    let kind = trigger_kind_from_u8(st.trigger_kind.load(Ordering::Acquire));

    // 高频鼠标移动快路径：除右键长按等待期间外完全零锁、零堆分配、纳秒级透传
    if msg == WM_MOUSEMOVE {
        if kind != TriggerKind::RightLongPress
            || overlay_visible
            || !st.right_pending_fast.load(Ordering::Acquire)
        {
            return CallNextHookEx(None, code, wparam, lparam);
        }
        if let Some(mut r) = st.right_state.try_lock() {
            if r.pending && !r.fired {
                let dx = (info.pt.x - r.start_x).abs();
                let dy = (info.pt.y - r.start_y).abs();
                if dx > LONG_PRESS_CANCEL_DIST_PX || dy > LONG_PRESS_CANCEL_DIST_PX {
                    r.pending = false;
                    r.drag_forwarded = true;
                    st.right_pending_fast.store(false, Ordering::Release);
                    st.right_cv.notify_all();
                    drop(r);
                    // 用户想执行右键拖拽，经顺序队列补发按下事件，并记录 drag_forwarded 保障后续 UP 严格保序
                    enqueue_inject(InjectCmd::RightDown);
                }
            }
        }
        return CallNextHookEx(None, code, wparam, lparam);
    }

    // 轮盘可见且开启「点击空白处关闭轮盘」时，零锁异步通知主线程做精确命中过滤，
    // 始终透传 CallNextHookEx，绝不吞掉底层鼠标点击。
    if msg == WM_LBUTTONDOWN {
        if should_emit_outside_click(
            overlay_visible,
            st.overlay_modal_open.load(Ordering::Acquire),
            st.click_outside_to_close.load(Ordering::Acquire),
        ) {
            emit_event(HookEvent::OutsideClick {
                x: info.pt.x,
                y: info.pt.y,
            });
        }
        return CallNextHookEx(None, code, wparam, lparam);
    }

    // 轮盘可见且光标位于轮盘矩形内时截获滚轮驱动内环滚动，绝不滚动底层窗口
    if msg == WM_MOUSEWHEEL {
        if overlay_visible {
            let bounds = st.overlay_bounds.try_lock().and_then(|g| *g);
            if should_intercept_wheel(true, bounds, info.pt.x, info.pt.y) {
                let delta = ((info.mouseData >> 16) as i16) as i32;
                emit_event(HookEvent::Wheel { delta });
                return LRESULT(1);
            }
        }
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let xbutton = ((info.mouseData >> 16) & 0xFFFF) as u16;

    match kind {
        TriggerKind::XButton1 => {
            if msg == WM_XBUTTONDOWN && xbutton == XBUTTON1 {
                if should_exempt_now_nonblocking(st, overlay_visible) {
                    return CallNextHookEx(None, code, wparam, lparam);
                }
                st.trigger_held.store(true, Ordering::Release);
                emit_event(HookEvent::TriggerDown {
                    x: info.pt.x,
                    y: info.pt.y,
                });
                return LRESULT(1);
            }
            if msg == WM_XBUTTONUP
                && xbutton == XBUTTON1
                && st.trigger_held.swap(false, Ordering::AcqRel)
            {
                emit_event(HookEvent::TriggerUp);
                return LRESULT(1);
            }
        }
        TriggerKind::XButton2 => {
            if msg == WM_XBUTTONDOWN && xbutton == XBUTTON2 {
                if should_exempt_now_nonblocking(st, overlay_visible) {
                    return CallNextHookEx(None, code, wparam, lparam);
                }
                st.trigger_held.store(true, Ordering::Release);
                emit_event(HookEvent::TriggerDown {
                    x: info.pt.x,
                    y: info.pt.y,
                });
                return LRESULT(1);
            }
            if msg == WM_XBUTTONUP
                && xbutton == XBUTTON2
                && st.trigger_held.swap(false, Ordering::AcqRel)
            {
                emit_event(HookEvent::TriggerUp);
                return LRESULT(1);
            }
        }
        TriggerKind::Middle => {
            if msg == WM_MBUTTONDOWN {
                if should_exempt_now_nonblocking(st, overlay_visible) {
                    return CallNextHookEx(None, code, wparam, lparam);
                }
                st.trigger_held.store(true, Ordering::Release);
                emit_event(HookEvent::TriggerDown {
                    x: info.pt.x,
                    y: info.pt.y,
                });
                return LRESULT(1);
            }
            if msg == WM_MBUTTONUP && st.trigger_held.swap(false, Ordering::AcqRel) {
                emit_event(HookEvent::TriggerUp);
                return LRESULT(1);
            }
        }
        TriggerKind::RightLongPress => {
            // 当轮盘本身已显示时放行右键，供槽位右键菜单正常使用
            if !overlay_visible {
                if msg == WM_RBUTTONDOWN {
                    if should_exempt_now_nonblocking(st, false) {
                        return CallNextHookEx(None, code, wparam, lparam);
                    }
                    let Some(mut r) = st.right_state.try_lock() else {
                        return CallNextHookEx(None, code, wparam, lparam);
                    };
                    let gen = st.right_gen.fetch_add(1, Ordering::AcqRel) + 1;
                    r.pending = true;
                    r.fired = false;
                    r.drag_forwarded = false;
                    r.generation = gen;
                    r.start_x = info.pt.x;
                    r.start_y = info.pt.y;
                    st.right_pending_fast.store(true, Ordering::Release);
                    st.right_cv.notify_all();
                    return LRESULT(1);
                }
                if msg == WM_RBUTTONUP {
                    let Some(mut r) = st.right_state.try_lock() else {
                        return CallNextHookEx(None, code, wparam, lparam);
                    };
                    if r.drag_forwarded {
                        r.drag_forwarded = false;
                        r.pending = false;
                        r.fired = false;
                        st.right_pending_fast.store(false, Ordering::Release);
                        drop(r);
                        // 吞掉真实 UP 并入队到同一顺序通道，防止抢在注入 RightDown 前到达 OS 导致右键卡死
                        enqueue_inject(InjectCmd::RightUp);
                        return LRESULT(1);
                    }
                    if r.pending {
                        let was_fired = r.fired;
                        r.pending = false;
                        r.fired = false;
                        st.right_pending_fast.store(false, Ordering::Release);
                        st.right_cv.notify_all();
                        drop(r);

                        if was_fired {
                            st.trigger_held.store(false, Ordering::Release);
                            emit_event(HookEvent::TriggerUp);
                        } else {
                            // 短按右键：经顺序队列补发完整右键点击
                            enqueue_inject(InjectCmd::RightClick);
                        }
                        return LRESULT(1);
                    }
                }
            } else if msg == WM_RBUTTONUP && st.trigger_held.swap(false, Ordering::AcqRel) {
                st.right_pending_fast.store(false, Ordering::Release);
                if let Some(mut r) = st.right_state.try_lock() {
                    r.pending = false;
                    r.fired = false;
                    r.drag_forwarded = false;
                }
                emit_event(HookEvent::TriggerUp);
                return LRESULT(1);
            }
        }
        TriggerKind::Hotkey => {}
    }

    CallNextHookEx(None, code, wparam, lparam)
}

unsafe extern "system" fn keyboard_hook_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if SHUTTING_DOWN.load(Ordering::Acquire) {
        return CallNextHookEx(None, code, wparam, lparam);
    }
    if code < 0 {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let st = shared();
    if st.paused.load(Ordering::Acquire) {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
    let msg = wparam.0 as u32;
    let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
    let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
    let overlay_visible = st.overlay_visible.load(Ordering::Acquire);

    // 轮盘可见时 Esc 取消收起（若有右键菜单/重命名弹框，则交由前端分层关闭子层）
    if is_down && info.vkCode == VK_ESCAPE.0 as u32 && overlay_visible {
        if st.overlay_modal_open.load(Ordering::Acquire) {
            emit_event(HookEvent::EscapeSubmodal);
        } else {
            emit_event(HookEvent::Cancel);
        }
        return LRESULT(1);
    }

    // 处于原地改名 / 子菜单等模态输入态时，除 Esc 外放行全部按键避免干扰中文输入法或误触发
    if overlay_visible && st.overlay_modal_open.load(Ordering::Acquire) {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let trigger_kind = trigger_kind_from_u8(st.trigger_kind.load(Ordering::Acquire));
    let target_vk = st.hotkey_vk.load(Ordering::Acquire);

    // 轮盘可见且开启「打字即搜」时：按下 A-Z / 0-9（非当前触发热键本身，且未按 Ctrl/Alt/Win）
    // 吞掉该键并通知主线程收起轮盘、唤出内置文件检索浮层。
    if is_down && overlay_visible && st.type_to_search.load(Ordering::Acquire) {
        let vk = info.vkCode;
        let is_alnum = (0x41..=0x5A).contains(&vk) || (0x30..=0x39).contains(&vk);
        if is_alnum {
            let is_trigger_hotkey = trigger_kind == TriggerKind::Hotkey
                && vk == target_vk
                && is_hotkey_match(
                    &hotkey_from_atomics(target_vk, st.hotkey_mods.load(Ordering::Acquire)),
                    vk,
                );
            if !is_trigger_hotkey {
                let ctrl_down = is_modifier_down(VK_LCONTROL.0, VK_RCONTROL.0, VK_CONTROL.0);
                let alt_down = is_modifier_down(VK_LMENU.0, VK_RMENU.0, VK_MENU.0);
                let shift_down = is_modifier_down(VK_LSHIFT.0, VK_RSHIFT.0, VK_SHIFT.0);
                let win_down = (GetAsyncKeyState(VK_LWIN.0 as i32) as u16 & 0x8000) != 0
                    || (GetAsyncKeyState(VK_RWIN.0 as i32) as u16 & 0x8000) != 0;
                if let Some(ch) =
                    classify_type_to_search_char(vk, ctrl_down, alt_down, shift_down, win_down)
                {
                    emit_event(HookEvent::BeginTypeToSearch { ch });
                    return LRESULT(1);
                }
            }
        }
    }

    // 热路径零锁过滤：非 Hotkey 模式或非目标键码直接纳秒透传
    if trigger_kind != TriggerKind::Hotkey {
        return CallNextHookEx(None, code, wparam, lparam);
    }
    if info.vkCode != target_vk {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let binding = hotkey_from_atomics(target_vk, st.hotkey_mods.load(Ordering::Acquire));
    if is_down && is_hotkey_match(&binding, info.vkCode) {
        let already_held = st.hotkey_held.load(Ordering::Acquire);
        // 仅在首次按下准备呼出时检查豁免；若已处于按住状态（如 Esc 收起后未松手产生的重复键），
        // 仍须吞掉重复 DOWN 以确保后续 KEYUP 配对吞掉，防止向全屏应用注入不配对按键。
        if !already_held && should_exempt_now_nonblocking(st, overlay_visible) {
            return CallNextHookEx(None, code, wparam, lparam);
        }
        if !st.hotkey_held.swap(true, Ordering::AcqRel) {
            let (x, y) = current_cursor_or_fallback(st);
            emit_event(HookEvent::TriggerDown { x, y });
        }
        return LRESULT(1);
    }
    if is_up && st.hotkey_held.swap(false, Ordering::AcqRel) {
        emit_event(HookEvent::TriggerUp);
        return LRESULT(1);
    }

    CallNextHookEx(None, code, wparam, lparam)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    static TEST_SERIAL_LOCK: Mutex<()> = Mutex::new(());

    fn make_test_shared(inject_tx: Option<Sender<InjectCmd>>, drag_forwarded: bool) -> HookShared {
        let default_cfg = TriggerConfig::default();
        HookShared {
            trigger_kind: AtomicU8::new(trigger_kind_to_u8(&default_cfg.kind)),
            hotkey_vk: AtomicU32::new(default_cfg.hotkey.key_code),
            hotkey_mods: AtomicU8::new(pack_hotkey_mods(&default_cfg.hotkey)),
            click_outside_to_close: AtomicBool::new(default_cfg.click_outside_to_close),
            config: Mutex::new(default_cfg),
            tx: Mutex::new(None),
            inject_tx: Mutex::new(inject_tx),
            paused: AtomicBool::new(false),
            overlay_visible: AtomicBool::new(true),
            overlay_modal_open: AtomicBool::new(true),
            type_to_search: AtomicBool::new(true),
            overlay_bounds: Mutex::new(None),
            notify_hwnd: AtomicIsize::new(0),
            notify_msg: AtomicU32::new(0),
            trigger_held: AtomicBool::new(true),
            hotkey_held: AtomicBool::new(true),
            hook_thread_id: AtomicU32::new(0),
            hooks_unhooked: AtomicBool::new(true),
            right_pending_fast: AtomicBool::new(true),
            right_state: Mutex::new(RightPressState {
                pending: true,
                fired: true,
                drag_forwarded,
                generation: 1,
                start_x: 0,
                start_y: 0,
            }),
            right_cv: Condvar::new(),
            right_timer_stop: AtomicBool::new(false),
            last_cursor_x: AtomicI32::new(0),
            last_cursor_y: AtomicI32::new(0),
            right_gen: AtomicU64::new(0),
        }
    }

    #[test]
    fn reset_hold_states_clears_flags_and_returns_right_up_when_drag_forwarded() {
        let _serial = TEST_SERIAL_LOCK.lock();
        SHUTTING_DOWN.store(false, Ordering::Release);
        let (inject_tx, inject_rx) = channel::<InjectCmd>();
        let st = make_test_shared(Some(inject_tx), true);

        // 模拟隐藏 overlay 时不应清零 trigger_held / hotkey_held
        st.overlay_visible.store(false, Ordering::SeqCst);
        st.overlay_modal_open.store(false, Ordering::SeqCst);
        assert!(st.trigger_held.load(Ordering::SeqCst));
        assert!(st.hotkey_held.load(Ordering::SeqCst));

        // reset_hold_states 应重置所有标志，并向同一顺序队列补发 RightUp
        reset_hold_states(&st);
        assert!(!st.trigger_held.load(Ordering::SeqCst));
        assert!(!st.hotkey_held.load(Ordering::SeqCst));
        assert!(!st.right_pending_fast.load(Ordering::Acquire));
        assert!(matches!(inject_rx.try_recv(), Ok(InjectCmd::RightUp)));
        let r = st.right_state.lock();
        assert!(!r.pending && !r.fired && !r.drag_forwarded);
    }

    #[test]
    fn shutdown_blocks_mouse_down_injection_and_never_emits_dangling_press() {
        let _serial = TEST_SERIAL_LOCK.lock();
        let (inject_tx, inject_rx) = channel::<InjectCmd>();
        let st = make_test_shared(Some(inject_tx), false);

        SHUTTING_DOWN.store(true, Ordering::Release);
        // 退出阶段尝试入队 RightDown / RightClick 必须被直接拦截
        enqueue_inject_on(&st, InjectCmd::RightDown);
        enqueue_inject_on(&st, InjectCmd::RightClick);
        reset_hold_states_for_shutdown(&st);
        assert!(inject_rx.try_recv().is_err());

        // 若此前确实发出过 RightDown（drag_forwarded == true），仅允许补发 RightUp 释放
        let (inject_tx2, inject_rx2) = channel::<InjectCmd>();
        let st2 = make_test_shared(Some(inject_tx2), true);
        reset_hold_states_for_shutdown(&st2);
        assert!(matches!(inject_rx2.try_recv(), Ok(InjectCmd::RightUp)));
        assert!(inject_rx2.try_recv().is_err());

        SHUTTING_DOWN.store(false, Ordering::Release);
    }

    #[test]
    fn hook_controller_starts_and_stops_cleanly_within_budget() {
        let _serial = TEST_SERIAL_LOCK.lock();
        let (ctrl, _rx) = HookController::start(TriggerConfig::default())
            .expect("hook controller should start");
        assert!(!is_shutting_down());
        assert!(!shared().hooks_unhooked.load(Ordering::Acquire));
        assert_ne!(shared().hook_thread_id.load(Ordering::Acquire), 0);

        let t0 = Instant::now();
        ctrl.stop();
        // 再次调用应完全幂等且不死锁
        ctrl.stop();
        let elapsed = t0.elapsed();

        assert!(is_shutting_down());
        assert!(shared().hooks_unhooked.load(Ordering::Acquire));
        assert_eq!(shared().hook_thread_id.load(Ordering::Acquire), 0);
        assert!(
            elapsed < Duration::from_secs(2),
            "hook shutdown took too long: {elapsed:?}"
        );
    }

    #[test]
    fn single_function_key_f8_matches_without_modifiers() {
        let f8 = HotkeyBinding {
            ctrl: false,
            alt: false,
            shift: false,
            win: false,
            key_code: 119,
            display: "F8".to_string(),
        };
        assert!(match_hotkey_with_mods(&f8, 119, false, false, false, false));
        assert!(!match_hotkey_with_mods(&f8, 119, true, false, false, false));
        assert!(!match_hotkey_with_mods(&f8, 118, false, false, false, false));
    }

    #[test]
    fn wheel_intercepts_only_when_overlay_visible_and_cursor_inside() {
        let bounds = ScreenRect {
            left: 100,
            top: 200,
            right: 900,
            bottom: 1000,
        };
        assert!(!should_intercept_wheel(false, Some(bounds), 500, 500));
        assert!(!should_intercept_wheel(true, None, 500, 500));
        assert!(!should_intercept_wheel(true, Some(bounds), 50, 500));
        assert!(should_intercept_wheel(true, Some(bounds), 500, 500));
        assert!(should_intercept_wheel(true, Some(bounds), 100, 200));
        assert!(should_intercept_wheel(true, Some(bounds), 900, 1000));
    }

    #[test]
    fn outside_click_hook_filter_and_atomic_sync_work() {
        assert!(should_emit_outside_click(true, false, true));
        assert!(!should_emit_outside_click(false, false, true));
        assert!(!should_emit_outside_click(true, true, true));
        assert!(!should_emit_outside_click(true, false, false));

        let st = make_test_shared(None, false);
        let mut cfg = TriggerConfig::default();
        assert!(st.click_outside_to_close.load(Ordering::Acquire));

        cfg.click_outside_to_close = false;
        sync_config_atomics(&st, &cfg);
        assert!(!st.click_outside_to_close.load(Ordering::Acquire));

        cfg.click_outside_to_close = true;
        sync_config_atomics(&st, &cfg);
        assert!(st.click_outside_to_close.load(Ordering::Acquire));
    }

    #[test]
    fn hook_controller_pause_state_toggles_cleanly() {
        let _serial = TEST_SERIAL_LOCK.lock();
        let (ctrl, _rx) = HookController::start(TriggerConfig::default())
            .expect("hook controller should start");
        assert!(!ctrl.is_paused());

        ctrl.set_paused(true);
        assert!(ctrl.is_paused());

        ctrl.set_paused(false);
        assert!(!ctrl.is_paused());

        ctrl.stop();
    }

    #[test]
    fn type_to_search_classifier_accepts_alnum_and_rejects_modifiers() {
        assert_eq!(classify_type_to_search_char(0x41, false, false, false, false), Some('a'));
        assert_eq!(classify_type_to_search_char(0x5A, false, false, true, false), Some('Z'));
        assert_eq!(classify_type_to_search_char(0x35, false, false, false, false), Some('5'));
        // Shift + 数字应被过滤（避免符号键误触发）
        assert_eq!(classify_type_to_search_char(0x31, false, false, true, false), None);
        // Ctrl / Alt / Win 组合键一律拒绝
        assert_eq!(classify_type_to_search_char(0x43, true, false, false, false), None);
        assert_eq!(classify_type_to_search_char(0x46, false, true, false, false), None);
        assert_eq!(classify_type_to_search_char(0x52, false, false, false, true), None);
        // 非字母数字键拒绝
        assert_eq!(classify_type_to_search_char(0x20, false, false, false, false), None);
        assert_eq!(classify_type_to_search_char(0x70, false, false, false, false), None);
    }
}
