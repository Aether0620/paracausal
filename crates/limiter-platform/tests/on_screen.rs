//! The real overlay windows, looked at on the real screen: over Destiny if it
//! runs, or else over the main screen. It needs the screen for some seconds, so
//! it only runs when asked:
//!
//! `cargo test -p limiter-platform --test on_screen -- --ignored`
//!
//! `--at X,Y` puts the widgets over the screen that has this corner instead.
//! `--protected` hides them from recordings, and looks whether they are.
//!
//! It is safe while the game runs. Every window over it is small, lets clicks
//! through and never becomes active, and the main window is outside of every
//! screen. Nothing is pressed, and only pixels under its own windows are read.
//!
//! Not with the normal test harness: windows belong to the main thread.

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if !args.iter().any(|arg| arg == "--ignored") {
        println!("ignored: needs the screen, run it with --ignored");
        return;
    }
    #[cfg(windows)]
    real::main(&args);
}

#[cfg(windows)]
mod real {
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use eframe::egui::{self, pos2, vec2, Color32, ViewportBuilder, ViewportId};
    use limiter_model::{
        AppEvent, AppSnapshot, ModuleId, ModuleState, Port, RealWindow, Rgb, ScreenRect, Settings,
        UiCommand,
    };
    use limiter_platform::frame;
    use limiter_ui::{Backend, UiApp, Waker};
    use windows::core::{w, BOOL, HSTRING, PCWSTR};
    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleDC, CreateDIBSection, CreateSolidBrush, DeleteDC, DeleteObject,
        GetDC, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, CAPTUREBLT, DIB_RGB_COLORS,
        SRCCOPY,
    };
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Shell::SHQueryUserNotificationState;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
        EnumWindows, FindWindowW, GetClassNameW, GetForegroundWindow, GetSystemMetrics,
        GetTopWindow, GetWindow, GetWindowDisplayAffinity, GetWindowLongPtrW,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible, PeekMessageW, PostMessageW,
        RegisterClassW, SetLayeredWindowAttributes, SetWindowPos, SetWindowsHookExW,
        WindowFromPoint, GWL_EXSTYLE, GWL_STYLE, GW_HWNDNEXT, HCBT_ACTIVATE, LWA_ALPHA, MSG,
        PM_REMOVE, SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE, SWP_SHOWWINDOW,
        WDA_EXCLUDEFROMCAPTURE, WH_CBT, WM_MOUSEMOVE, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    const WIDGETS: [&str; 4] = [
        "Paracausal Overlay: Logo",
        "Paracausal Overlay: Module badges",
        "Paracausal Overlay: Net monitor",
        "Paracausal Crosshair",
    ];
    /// A window as preview 6 made it, which the user could see in the game.
    const LIKE_PREVIEW_6: &str = "limiter screen test, as in preview 6";

    /// How often one of our windows wanted to become active.
    static REFUSED: AtomicU32 = AtomicU32::new(0);

    /// Refuses that any window of this thread becomes active.
    unsafe extern "system" fn never_active(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HCBT_ACTIVATE as i32 {
            REFUSED.fetch_add(1, SeqCst);
            return LRESULT(1);
        }
        // SAFETY: passes on what Windows sent.
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }

    #[derive(Default)]
    struct Fake {
        snapshot: Mutex<AppSnapshot>,
        waker: Mutex<Option<Waker>>,
        shown: Mutex<Vec<(&'static str, Option<RealWindow>)>>,
    }

    impl Fake {
        fn publish(&self, change: impl FnOnce(&mut AppSnapshot)) {
            let mut snapshot = self.snapshot.lock().unwrap();
            change(&mut snapshot);
            let now = snapshot.clone();
            drop(snapshot);
            let waker = self.waker.lock().unwrap().clone();
            waker.unwrap().snapshot_changed(&now);
        }

        /// Repaints of the main window since the last call.
        fn repaints(&self) -> u32 {
            let waker = self.waker.lock().unwrap().clone();
            let numbers = waker.unwrap().window_numbers();
            let main = numbers.iter().find(|w| w.name == "Main window");
            main.map_or(0, |w| w.repaints)
        }
    }

    impl Backend for Fake {
        fn snapshot(&self) -> Arc<AppSnapshot> {
            Arc::new(self.snapshot.lock().unwrap().clone())
        }
        fn send(&self, command: UiCommand) {
            if let UiCommand::WindowShown { name, real } = command {
                self.shown.lock().unwrap().push((name, real));
            }
        }
        fn take_events(&self) -> Vec<AppEvent> {
            Vec::new()
        }
        fn set_waker(&self, waker: Waker) {
            *self.waker.lock().unwrap() = Some(waker);
        }
        fn remove_frame(&self, title: &str) -> bool {
            frame::remove(title)
        }
        fn window(&self, title: &str) -> Option<isize> {
            frame::window(title)
        }
        fn cloak(&self, window: isize, on: bool) -> bool {
            frame::cloak(window, on)
        }
        fn real_window(&self, window: isize) -> Option<RealWindow> {
            let real = frame::real(window)?;
            let (left, top, right, bottom) = real.place;
            Some(RealWindow {
                visible: real.visible,
                cloaked: real.cloaked,
                blank: real.blank,
                topmost: real.topmost,
                place: ScreenRect {
                    x: left,
                    y: top,
                    width: right.abs_diff(left),
                    height: bottom.abs_diff(top),
                },
            })
        }
    }

    /// The app, and a window as preview 6 made it.
    struct Probe {
        app: UiApp,
        area: ScreenRect,
    }

    impl eframe::App for Probe {
        fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
            self.app.clear_color(visuals)
        }
        fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
            self.app.logic(ctx, frame);
        }
        fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
            self.app.ui(ui, frame);
            let points = ui.ctx().pixels_per_point();
            let at = pos2(self.area.x as f32 + 60.0, self.area.y as f32 + 300.0);
            let builder = ViewportBuilder::default()
                .with_title(LIKE_PREVIEW_6)
                .with_position(at / points)
                .with_inner_size(vec2(120.0, 40.0) / points)
                .with_clamp_size_to_monitor_size(false)
                .with_decorations(false)
                .with_has_shadow(false)
                .with_resizable(false)
                .with_transparent(true)
                .with_always_on_top()
                .with_taskbar(false)
                .with_active(false)
                .with_mouse_passthrough(true);
            let id = ViewportId::from_hash_of(LIKE_PREVIEW_6);
            ui.ctx().show_viewport_deferred(id, builder, |ui, _| {
                let inner = ui.max_rect().shrink(8.0);
                ui.painter()
                    .rect_filled(inner, 0.0, Color32::from_rgb(255, 0, 255));
            });
        }
    }

    /// The pixels on the screen there, as 0xRRGGBB. Only for places that one of
    /// the test's own windows has.
    fn pixels((left, top, right, bottom): (i32, i32, i32, i32)) -> Vec<u32> {
        let (width, height) = ((right - left).max(1), (bottom - top).max(1));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        // SAFETY: the bitmap has `width * height` pixels of four bytes and is
        // read before it is deleted. All handles are released.
        unsafe {
            let screen = GetDC(None);
            let memory = CreateCompatibleDC(Some(screen));
            let bitmap =
                CreateDIBSection(Some(screen), &info, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
            let old = SelectObject(memory, bitmap.into());
            let how = SRCCOPY | CAPTUREBLT;
            BitBlt(memory, 0, 0, width, height, Some(screen), left, top, how).unwrap();
            let all = std::slice::from_raw_parts(bits.cast::<u32>(), (width * height) as usize);
            let all = all.iter().map(|pixel| pixel & 0x00FF_FFFF).collect();
            SelectObject(memory, old);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(memory);
            ReleaseDC(None, screen);
            all
        }
    }

    fn count(pixels: &[u32], is: impl Fn(u32, u32, u32) -> bool) -> usize {
        let of = |p: &&u32| is(**p >> 16, **p >> 8 & 0xFF, **p & 0xFF);
        pixels.iter().filter(of).count()
    }

    /// The colour that the widgets have here.
    fn ours(r: u32, g: u32, b: u32) -> bool {
        r > 200 && g < 60 && b > 200
    }

    fn green(r: u32, g: u32, b: u32) -> bool {
        r < 30 && g > 225 && b < 30
    }

    /// A small green window right under this one. What is transparent is green.
    struct Backing(HWND);

    impl Backing {
        fn under(window: isize, (left, top, right, bottom): (i32, i32, i32, i32)) -> Self {
            unsafe extern "system" fn handler(
                window: HWND,
                message: u32,
                wparam: WPARAM,
                lparam: LPARAM,
            ) -> LRESULT {
                // SAFETY: passes on what Windows sent.
                unsafe { DefWindowProcW(window, message, wparam, lparam) }
            }
            // SAFETY: the class and its strings outlive the window, which is of
            // this thread.
            unsafe {
                let class = WNDCLASSW {
                    lpfnWndProc: Some(handler),
                    lpszClassName: w!("limiter screen test"),
                    hbrBackground: CreateSolidBrush(COLORREF(0x0000_FF00)),
                    ..Default::default()
                };
                RegisterClassW(&class);
                let own = CreateWindowExW(
                    WS_EX_TOOLWINDOW
                        | WS_EX_NOACTIVATE
                        | WS_EX_TRANSPARENT
                        | WS_EX_LAYERED
                        | WS_EX_TOPMOST,
                    class.lpszClassName,
                    w!("limiter screen test"),
                    WS_POPUP,
                    left,
                    top,
                    right - left,
                    bottom - top,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap();
                SetLayeredWindowAttributes(own, COLORREF(0), 255, LWA_ALPHA).unwrap();
                let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
                let after = Some(HWND(window as _));
                SetWindowPos(own, after, left, top, right - left, bottom - top, flags).unwrap();
                let own = Self(own);
                own.pump(Duration::from_millis(150));
                own
            }
        }

        fn pump(&self, time: Duration) {
            let began = Instant::now();
            while began.elapsed() < time {
                let mut message = MSG::default();
                // SAFETY: a window of this thread.
                unsafe {
                    while PeekMessageW(&mut message, Some(self.0), 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&message);
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    impl Drop for Backing {
        fn drop(&mut self) {
            // SAFETY: a window of this thread.
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }

    fn find(title: &str) -> Option<isize> {
        // SAFETY: the string outlives the call.
        let window = unsafe { FindWindowW(PCWSTR::null(), &HSTRING::from(title)) };
        window.ok().map(|window| window.0 as isize)
    }

    fn process_of(window: HWND) -> u32 {
        let mut process = 0;
        // SAFETY: the pointer is valid for the call.
        unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
        process
    }

    /// Destiny's largest visible window, if it runs.
    fn game() -> Option<HWND> {
        struct Search(u32, Option<(i32, HWND)>);
        unsafe extern "system" fn check(window: HWND, search: LPARAM) -> BOOL {
            // SAFETY: `game` passes a valid pointer.
            let search = unsafe { &mut *(search.0 as *mut Search) };
            // SAFETY: a plain question.
            let visible = unsafe { IsWindowVisible(window) }.as_bool();
            if visible && process_of(window) == search.0 {
                let place = frame::real(window.0 as isize).map_or((0, 0, 0, 0), |r| r.place);
                let size = (place.2 - place.0) * (place.3 - place.1);
                if search.1.is_none_or(|(largest, _)| size > largest) {
                    search.1 = Some((size, window));
                }
            }
            true.into()
        }
        let list = std::process::Command::new("tasklist")
            .args(["/NH", "/FO", "CSV", "/FI", "IMAGENAME eq destiny2.exe"])
            .output()
            .unwrap();
        let list = String::from_utf8_lossy(&list.stdout).into_owned();
        let process = list.split("\",\"").nth(1)?.parse().ok()?;
        let mut search = Search(process, None);
        // SAFETY: `search` outlives the call.
        let _ = unsafe { EnumWindows(Some(check), LPARAM(&raw mut search as isize)) };
        search.1.map(|(_, window)| window)
    }

    /// How many windows are above this one.
    fn depth(window: HWND) -> Option<usize> {
        let mut depth = 0;
        // SAFETY: plain questions.
        unsafe {
            let mut next = GetTopWindow(None).ok();
            while let Some(other) = next {
                if other == window {
                    return Some(depth);
                }
                depth += 1;
                next = GetWindow(other, GW_HWNDNEXT).ok();
            }
        }
        None
    }

    pub fn main(args: &[String]) {
        let screen = args.iter().position(|arg| arg == "--at").map(|at| {
            let corner = args[at + 1].split(',').map(|n| n.parse().unwrap());
            corner.collect::<Vec<i32>>()
        });
        // SAFETY: the function outlives the process, and the hook is only for
        // this thread, which has all windows of the app.
        unsafe { SetWindowsHookExW(WH_CBT, Some(never_active), None, GetCurrentThreadId()) }
            .unwrap();
        // Should anything hang, no window stays on the screen.
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(30));
            println!("took too long");
            std::process::exit(2);
        });

        let protected = args.iter().any(|arg| arg == "--protected");
        let mut settings = Settings::default();
        settings.overlay.hide_from_recordings = protected;
        let color = Rgb(255, 0, 255);
        settings.overlay.app_icon = true;
        settings.overlay.color = Some(color);
        settings.overlay.net_monitor.enabled = true;
        settings.crosshair.enabled = true;
        settings.crosshair.color = color;
        settings.crosshair.size = 12;

        let game = game().map(|window| window.0 as isize);
        let fake = Arc::new(Fake::default());
        let mut options = limiter_ui::native_options(&settings);
        options.centered = false;
        options.viewport = options
            .viewport
            .with_active(false)
            .with_taskbar(false)
            .with_position(pos2(-20000.0, -20000.0));
        eframe::run_native(
            "limiter screen test",
            options,
            Box::new(move |cc| {
                // Only now does the process see real pixels.
                // SAFETY: no pointers.
                let size =
                    unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
                let of_game = game.filter(|_| screen.is_none()).and_then(frame::real);
                let (left, top, right, bottom) = match (&screen, of_game) {
                    (Some(at), _) => (at[0], at[1], at[0] + size.0, at[1] + size.1),
                    (None, Some(game)) => game.place,
                    (None, None) => (0, 0, size.0, size.1),
                };
                let area = ScreenRect {
                    x: left,
                    y: top,
                    width: right.abs_diff(left),
                    height: bottom.abs_diff(top),
                };
                let app = UiApp::new(&cc.egui_ctx, settings, fake.clone());
                std::thread::spawn(move || {
                    let look = || look(&fake, game, area, protected);
                    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(look));
                    // The window loop has no other end.
                    std::process::exit(i32::from(failed.is_err()));
                });
                Ok(Box::new(Probe { app, area }))
            }),
        )
        .unwrap();
    }

    fn describe_game(game: Option<isize>) {
        let Some(game) = game else {
            println!("Destiny: no window");
            return;
        };
        let window = HWND(game as _);
        // SAFETY: plain questions.
        unsafe {
            println!(
                "Destiny: in front {}, minimised {}, style {:#x}, extended {:#x}, above it {:?}, {:?}",
                GetForegroundWindow() == window,
                IsIconic(window).as_bool(),
                GetWindowLongPtrW(window, GWL_STYLE),
                GetWindowLongPtrW(window, GWL_EXSTYLE),
                depth(window),
                frame::real(game),
            );
            let (mut own, mut others) = (0, Vec::new());
            let mut next = GetTopWindow(None).ok();
            while let Some(other) = next.filter(|other| *other != window) {
                let seen = frame::real(other.0 as isize);
                let (right, bottom) =
                    (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
                let over = |p: (i32, i32, i32, i32)| {
                    p.0 < right && p.1 < bottom && p.2 > 0 && p.3 > 0 && p.2 > p.0 && p.3 > p.1
                };
                if let Some(seen) = seen.filter(|s| s.visible && !s.cloaked && over(s.place)) {
                    if process_of(other) == std::process::id() {
                        own += 1;
                    } else {
                        others.push(seen.place);
                    }
                }
                next = GetWindow(other, GW_HWNDNEXT).ok();
            }
            println!("visible above it: {own} of this test, and others at {others:?}");
            // 3 is exclusive fullscreen.
            println!(
                "Windows' notification state: {:?}",
                SHQueryUserNotificationState()
            );
        }
    }

    fn look(fake: &Fake, game: Option<isize>, area: ScreenRect, protected: bool) {
        std::thread::sleep(Duration::from_millis(700));
        describe_game(game);
        let mut failed = Vec::new();
        fake.publish(|s| {
            s.game.running = true;
            s.game.focused = true;
            s.game.window = Some(area);
            let on = ModuleState {
                active_since: Some(Instant::now()),
                ..Default::default()
            };
            s.modules.insert(ModuleId::Dl3074, on);
        });

        // White for even one frame would be a flash.
        let (began, mut whitest, mut looks) = (Instant::now(), (0.0, ""), 0);
        while began.elapsed() < Duration::from_millis(2500) {
            for title in WIDGETS {
                let real = find(title).and_then(frame::real);
                let Some(real) = real.filter(|real| real.visible && !real.cloaked) else {
                    continue;
                };
                let seen = pixels(real.place);
                let white = count(&seen, |r, g, b| r + g + b == 765) as f32 / seen.len() as f32;
                looks += 1;
                if white > whitest.0 {
                    whitest = (white, title);
                }
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        println!("most white in {looks} looks: {whitest:?}");
        if whitest.0 > 0.5 {
            failed.push(format!("white: {whitest:?}"));
        }
        for (name, real) in fake.shown.lock().unwrap().iter() {
            println!("the app was told: {name} {real:?}");
            if !real.is_some_and(|real| real.is_shown()) {
                failed.push(format!("{name} was not shown at first: {real:?}"));
            }
        }
        if protected {
            for title in WIDGETS {
                let window = find(title).unwrap();
                let mut affinity = 0;
                // SAFETY: the pointer is valid for the call.
                unsafe { GetWindowDisplayAffinity(HWND(window as _), &mut affinity) }.unwrap();
                let real = frame::real(window).unwrap();
                let painted = count(&pixels(real.place), ours);
                println!("{title}: affinity {affinity:#x}, {painted} pixels in a recording");
                if affinity != WDA_EXCLUDEFROMCAPTURE.0 || painted > 0 {
                    failed.push(format!("{title} is in recordings"));
                }
            }
            assert!(failed.is_empty(), "{failed:#?}");
            return;
        }

        for title in WIDGETS.into_iter().chain([LIKE_PREVIEW_6]) {
            failed.extend(look_at(title, game));
        }
        // As when the user goes to another window, and back to the game.
        for focused in [false, true, false, true] {
            fake.publish(|s| s.game.focused = focused);
            std::thread::sleep(Duration::from_millis(400));
            for title in WIDGETS {
                let real = find(title).and_then(frame::real).unwrap();
                let painted = count(&pixels(real.place), ours);
                println!("game in front {focused}: {title} has {painted} pixels");
                if (painted >= 10) != focused {
                    failed.push(format!("{title}: {painted} pixels, in front {focused}"));
                }
            }
        }
        // SAFETY: no arguments.
        let front = unsafe { GetForegroundWindow() };
        if process_of(front) == std::process::id() {
            failed.push("one of our windows is in front".into());
        }
        println!("refused to become active: {}", REFUSED.load(SeqCst));
        describe_game(game);

        failed.extend(repaints(fake));
        assert!(failed.is_empty(), "{failed:#?}");
        println!("all is as it should be");
    }

    fn look_at(title: &str, game: Option<isize>) -> Vec<String> {
        let mut failed = Vec::new();
        let Some(window) = find(title) else {
            return vec![format!("{title} does not exist")];
        };
        let hwnd = HWND(window as _);
        let real = frame::real(window).unwrap();
        // SAFETY: a plain question.
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
        let (left, top, right, bottom) = real.place;
        let seen = pixels(real.place);
        let (painted, all) = (count(&seen, ours), seen.len());
        let center = POINT {
            x: (left + right) / 2,
            y: (top + bottom) / 2,
        };
        // SAFETY: a plain question.
        let hit = unsafe { WindowFromPoint(center) };
        let above_game = game.map(|game| depth(hwnd) < depth(HWND(game as _)));

        let backing = Backing::under(window, real.place);
        let backed = pixels(real.place);
        let (still, through) = (count(&backed, ours), count(&backed, green));
        drop(backing);

        let on = |style_bit: u32| style as u32 & style_bit != 0;
        println!(
            "{title}: {real:?}, layered {}, transparent {}, noactivate {}, above the game \
             {above_game:?}; of {all} pixels {painted} have its colour; over green {still}, and \
             {through} show the green",
            on(WS_EX_LAYERED.0),
            on(WS_EX_TRANSPARENT.0),
            on(WS_EX_NOACTIVATE.0),
        );
        if painted < 10 || still < 10 {
            failed.push(format!("{title} is not on the screen"));
        }
        if through == 0 {
            failed.push(format!("{title} is not transparent"));
        }
        if process_of(hit) == std::process::id() {
            let mut class = [0; 64];
            // SAFETY: the buffer is valid for the call.
            let length = unsafe { GetClassNameW(hit, &mut class) } as usize;
            let class = String::from_utf16_lossy(&class[..length]);
            failed.push(format!("{title} takes clicks ({class})"));
        }
        if above_game == Some(false) {
            failed.push(format!("{title} is under the game"));
        }
        // That of preview 6 was never told how to show its layer.
        let blank = real.blank && title != LIKE_PREVIEW_6;
        if blank || real.cloaked || !real.visible || !real.topmost {
            failed.push(format!("{title}: {real:?}"));
        }
        failed
    }

    /// How often the main window paints. It gets its own mouse messages, so that
    /// the real mouse is not touched.
    fn repaints(fake: &Fake) -> Vec<String> {
        let mut failed = Vec::new();
        let time = Duration::from_secs(3);
        let main = HWND(find(limiter_ui::APP_NAME).expect("the main window") as _);
        // Only ever to a window of this test.
        assert_eq!(process_of(main), std::process::id());

        std::thread::sleep(Duration::from_secs(1));
        fake.repaints();
        // As in the game: traffic in every snapshot.
        for n in 0..30 {
            fake.publish(|s| s.stats.entry(Port::P3074).or_default().packets = n);
            std::thread::sleep(time / 30);
        }
        let idle = fake.repaints() as f32 / time.as_secs_f32();

        let (began, mut sent) = (Instant::now(), 0);
        while began.elapsed() < time {
            sent += 1;
            let at = 300 + sent % 200;
            // SAFETY: carries no pointers.
            unsafe {
                let at = LPARAM(((at << 16) | at) as isize);
                let _ = PostMessageW(Some(main), WM_MOUSEMOVE, WPARAM(0), at);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let moving = fake.repaints() as f32 / time.as_secs_f32();
        println!(
            "main window: {idle:.1} repaints/s with traffic, {moving:.1} with {sent} moves of \
             the mouse"
        );
        if idle > 6.0 {
            failed.push(format!("{idle} repaints/s with nothing to do"));
        }
        if moving > 62.0 {
            failed.push(format!("{moving} repaints/s with the mouse"));
        }
        failed
    }
}
