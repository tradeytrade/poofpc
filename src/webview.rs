//! The web engine: one WebView2, installed with Windows, that keeps all its data in the session.
//!
//! Everything here runs on the UI thread, which also delivers WebView2's callbacks. They only take
//! notes in `events`; `browser` acts on them.

use crate::job::{self, Leaving};
use crate::vpath::is_reparse_point;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, BytesReceivedChangedEventHandler,
    CapturePreviewCompletedHandler, ClearBrowsingDataCompletedHandler, CoTaskMemPWSTR,
    ContextMenuRequestedEventHandler, CoreWebView2EnvironmentOptions,
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    DocumentTitleChangedEventHandler, DownloadStartingEventHandler, FocusChangedEventHandler,
    HistoryChangedEventHandler, LaunchingExternalUriSchemeEventHandler,
    NavigationCompletedEventHandler, NavigationStartingEventHandler,
    NewWindowRequestedEventHandler, PermissionRequestedEventHandler, ProcessFailedEventHandler,
    ScreenCaptureStartingEventHandler, SourceChangedEventHandler, StateChangedEventHandler,
    take_pwstr,
};
use windows::Win32::Foundation::{HGLOBAL, HWND, RECT};
use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, STREAM_SEEK_SET};
use windows::core::{BOOL, Interface, PCWSTR, PWSTR, Result};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, VK_CONTROL, VK_F5, VK_F6, VK_LEFT, VK_MENU, VK_RIGHT,
};

/// Shown as PoofPC's own start page.
pub const HOME: &str = "about:blank";

pub struct Engine(Rc<Shared>);

/// How often a browser that started outside the family is replaced before giving up.
const REPLACEMENTS: u32 = 2;

struct Shared {
    parent: HWND,
    data: PathBuf,
    replacements: Cell<u32>,
    /// Since when a browser that started outside the family has been ending.
    leaving: Cell<Option<Instant>>,
    /// Asks for a call from the UI thread within the given time.
    wake: Box<dyn Fn(Duration)>,
    state: RefCell<State>,
    events: RefCell<Vec<Event>>,
    loading: Cell<bool>,
}

enum State {
    Starting,
    Ready(View),
    Failed(Failure),
    Closed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The WebView2 runtime is not installed.
    Missing,
    /// Its data would not have stayed inside the session.
    Unsafe,
    /// Its processes would not have ended with PoofPC.
    Outside,
    /// The engine ended unexpectedly.
    Crashed,
    Other(String),
}

pub enum Event {
    Ready,
    /// The user clicked into the page.
    Focused,
    /// The user pressed the shortcut for the address bar.
    WantsAddress,
    /// An address that is neither http nor https was not opened.
    Blocked,
    Download(Download),
    /// The page as a PNG image.
    Picture(Vec<u8>),
    Cleared(bool),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page {
    pub address: String,
    pub title: String,
    pub loading: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
}

struct View {
    controller: ICoreWebView2Controller,
    page: ICoreWebView2,
    placed: Cell<Option<RECT>>,
}

impl From<windows::core::Error> for Failure {
    fn from(e: windows::core::Error) -> Self {
        // The message would be in the language of Windows.
        Failure::Other(format!("error {:#010x}", e.code().0))
    }
}

/// The version of the installed runtime, if there is one.
pub fn runtime() -> Option<String> {
    // SAFETY: a null folder means "the installed runtime".
    let version =
        text(|v| unsafe { GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), v) });
    Some(version).filter(|v| !v.is_empty())
}

/// Reads a text property. WebView2 allocates it and `take_pwstr` frees it.
fn text(get: impl FnOnce(*mut PWSTR) -> Result<()>) -> String {
    let mut value = PWSTR::null();
    match get(&mut value) {
        Ok(()) => take_pwstr(value),
        Err(_) => String::new(),
    }
}

/// Pages come from the web and nowhere else. Parts of a page may also be made by the page itself.
fn may_open(address: &str, part_of_page: bool) -> bool {
    let scheme = address.split(':').next().unwrap_or_default();
    match scheme.to_ascii_lowercase().as_str() {
        "http" | "https" => true,
        "about" => part_of_page || address == HOME,
        "data" | "blob" => part_of_page,
        _ => false,
    }
}

impl Engine {
    /// Starts the engine inside the window `parent`, with all its data in the folder `data`.
    /// If programs that were told to end are still ending, it starts right after them.
    pub fn start(parent: isize, data: &Path, wake: impl Fn(Duration) + 'static) -> Self {
        let engine = Engine(Rc::new(Shared {
            parent: HWND(parent as *mut _),
            data: data.to_owned(),
            replacements: Cell::new(0),
            leaving: Cell::new(None),
            wake: Box::new(wake),
            state: RefCell::new(State::Starting),
            events: RefCell::default(),
            loading: Cell::new(false),
        }));
        if job::all_ended() {
            engine.0.start();
        } else {
            engine.0.leaving.set(Some(Instant::now()));
            (engine.0.wake)(Duration::ZERO);
        }
        engine
    }

    /// Starts again once a browser that was not in the family has ended. To be called often.
    pub fn update(&self) {
        let Some(since) = self.0.leaving.get() else {
            return;
        };
        if job::all_ended() {
            self.0.leaving.set(None);
            self.0.start();
        } else if since.elapsed() > Duration::from_secs(10) {
            // `job::end_family` still takes care of it.
            self.0.leaving.set(None);
            self.0.finish(Err(Failure::Outside));
        } else {
            (self.0.wake)(Duration::from_millis(20));
        }
    }

    pub fn failure(&self) -> Option<Failure> {
        match &*self.0.state.borrow() {
            State::Failed(failure) => Some(failure.clone()),
            _ => None,
        }
    }

    pub fn is_ready(&self) -> bool {
        matches!(&*self.0.state.borrow(), State::Ready(_))
    }

    pub fn events(&self) -> Vec<Event> {
        self.0.events.take()
    }

    fn view<T>(&self, act: impl FnOnce(&View) -> Result<T>) -> Option<T> {
        match &*self.0.state.borrow() {
            State::Ready(view) => act(view).ok(),
            _ => None,
        }
    }

    pub fn page(&self) -> Page {
        // SAFETY: plain getters whose results outlive the calls.
        let page = self.view(|v| unsafe {
            let (mut back, mut forward) = (BOOL(0), BOOL(0));
            v.page.CanGoBack(&mut back)?;
            v.page.CanGoForward(&mut forward)?;
            Ok(Page {
                address: text(|t| v.page.Source(t)),
                title: text(|t| v.page.DocumentTitle(t)),
                loading: self.0.loading.get(),
                can_go_back: back.as_bool(),
                can_go_forward: forward.as_bool(),
            })
        });
        page.unwrap_or_default()
    }

    pub fn go(&self, address: &str) {
        // `NavigationStarting` does not see `view-source:`.
        if !may_open(address, false) {
            return self.0.note(Event::Blocked);
        }
        let address = CoTaskMemPWSTR::from(address);
        // SAFETY: the address outlives the call.
        self.view(|v| unsafe { v.page.Navigate(*address.as_ref().as_pcwstr()) });
    }

    pub fn back(&self) {
        // SAFETY: no arguments. The same holds for the next ones.
        self.view(|v| unsafe { v.page.GoBack() });
    }

    pub fn forward(&self) {
        // SAFETY: as above.
        self.view(|v| unsafe { v.page.GoForward() });
    }

    pub fn reload(&self) {
        // SAFETY: as above.
        self.view(|v| unsafe { v.page.Reload() });
    }

    pub fn stop(&self) {
        // SAFETY: as above.
        self.view(|v| unsafe { v.page.Stop() });
    }

    /// Shows the page in this part of the window, in pixels, or hides it.
    pub fn place(&self, place: Option<[i32; 4]>) {
        self.view(|v| {
            let place = place.map(|[left, top, right, bottom]| RECT {
                left,
                top,
                right,
                bottom,
            });
            if v.placed.replace(place) == place {
                return Ok(());
            }
            // SAFETY: called on the thread that created the controller.
            unsafe {
                if let Some(place) = place {
                    v.controller.SetBounds(place)?;
                    // Tells lists and dialogs of the page where on the screen they belong.
                    v.controller.NotifyParentWindowPositionChanged()?;
                }
                v.controller.SetIsVisible(place.is_some())
            }
        });
    }

    /// Moves the keyboard into the page.
    pub fn focus(&self) {
        // SAFETY: called on the thread that created the controller.
        self.view(|v| unsafe {
            v.controller
                .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC)
        });
    }

    /// Moves the keyboard back to PoofPC's own window.
    pub fn unfocus(&self) {
        // SAFETY: the parent window lives as long as the app and belongs to this thread.
        unsafe { SetFocus(self.0.parent.0) };
    }

    /// Takes a picture of the visible page. It arrives as an event.
    pub fn capture(&self) {
        let shared = self.0.clone();
        // SAFETY: the stream is shared with the callback, which keeps it alive.
        self.view(|v| unsafe {
            let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true)?;
            let filled = stream.clone();
            let done = CapturePreviewCompletedHandler::create(Box::new(move |result| {
                result?;
                let mut size = 0;
                filled.Seek(
                    0,
                    windows::Win32::System::Com::STREAM_SEEK_END,
                    Some(&mut size),
                )?;
                filled.Seek(0, STREAM_SEEK_SET, None)?;
                let mut image = vec![0; size as usize];
                let mut read = 0;
                filled
                    .Read(image.as_mut_ptr().cast(), size as u32, Some(&mut read))
                    .ok()?;
                image.truncate(read as usize);
                shared.note(Event::Picture(image));
                Ok(())
            }));
            v.page.CapturePreview(
                COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
                &stream,
                &done,
            )
        });
    }

    /// Deletes cookies, history, cache and everything else that websites stored.
    pub fn clear_data(&self) {
        let shared = self.0.clone();
        let done = ClearBrowsingDataCompletedHandler::create(Box::new(move |result| {
            shared.note(Event::Cleared(result.is_ok()));
            Ok(())
        }));
        // SAFETY: called on the thread that created the page.
        let started = self.view(|v| unsafe {
            let page: ICoreWebView2_13 = v.page.cast()?;
            let profile: ICoreWebView2Profile2 = page.Profile()?.cast()?;
            profile.ClearBrowsingDataAll(&done)
        });
        if started.is_none() {
            self.0.note(Event::Cleared(false));
        }
    }

    fn is_starting(&self) -> bool {
        self.0.leaving.get().is_none() && matches!(&*self.0.state.borrow(), State::Starting)
    }

    /// Closes the page and asks the engine's processes to exit. `job::end_family` waits for them.
    pub fn close(self) -> Leaving {
        // An engine that is still starting would go on starting processes, so let it finish first.
        let end = Instant::now() + Duration::from_secs(15);
        while self.is_starting() && Instant::now() < end {
            handle_messages();
            std::thread::sleep(Duration::from_millis(5));
        }
        self.end()
    }

    /// Like `close`, but never waits. An engine that is still starting has to be asked again later.
    pub fn retire(&self) -> Option<Leaving> {
        (!self.is_starting()).then(|| self.end())
    }

    /// Returns the processes that are now ending.
    fn end(&self) -> Leaving {
        let state = self.0.state.replace(State::Closed);
        self.0.events.take();
        let mut processes = Leaving::default();
        if let State::Ready(view) = state {
            for id in view.processes() {
                processes.add_browser(id);
            }
            // SAFETY: called on the thread that created the controller.
            let _ = unsafe { view.controller.Close() };
        }
        if self.0.leaving.take().is_some() {
            processes.add_cancelled();
        }
        processes
    }
}

impl Shared {
    fn note(&self, event: Event) {
        self.events.borrow_mut().push(event);
        (self.wake)(Duration::ZERO);
    }

    fn start(self: &Rc<Self>) {
        if let Err(failure) = self.begin(&self.data) {
            self.finish(Err(failure));
        }
    }

    fn begin(self: &Rc<Self>, data: &Path) -> std::result::Result<(), Failure> {
        if runtime().is_none() {
            return Err(Failure::Missing);
        }
        let real =
            std::fs::symlink_metadata(data).is_ok_and(|m| m.is_dir() && !is_reparse_point(&m));
        if !real {
            return Err(Failure::Unsafe);
        }
        // These variables can move the engine's data elsewhere or weaken it.
        for (name, _) in std::env::vars_os() {
            if name
                .to_string_lossy()
                .to_uppercase()
                .starts_with("WEBVIEW2_")
            {
                // SAFETY: always sound on Windows.
                unsafe { std::env::remove_var(name) };
            }
        }
        job::found_family().map_err(|e| Failure::Other(e.to_string()))?;

        let options = CoreWebView2EnvironmentOptions::default();
        // SAFETY: nothing else uses the options yet. The folder string outlives the call, and the
        // apartment is the one winit already set up.
        unsafe {
            options.set_exclusive_user_data_folder_access(true);
            options.set_language("en-US".to_owned());
            // Crash reports stay here instead of going to Microsoft.
            options.set_is_custom_crash_reporting_enabled(true);
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let shared = self.clone();
            let expected = data.to_owned();
            let created = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
                move |result, environment| {
                    let environment =
                        result.and(environment.ok_or_else(windows::core::Error::empty));
                    match environment {
                        Ok(environment) => shared.create_view(&expected, &environment),
                        Err(e) => shared.finish(Err(e.into())),
                    }
                    Ok(())
                },
            ));
            let folder = CoTaskMemPWSTR::from(plain(data).to_string_lossy().as_ref());
            CreateCoreWebView2EnvironmentWithOptions(
                PCWSTR::null(),
                *folder.as_ref().as_pcwstr(),
                &ICoreWebView2EnvironmentOptions::from(options),
                &created,
            )?;
        }
        Ok(())
    }

    fn create_view(self: &Rc<Self>, expected: &Path, from: &ICoreWebView2Environment) {
        // A policy of the administrator can still redirect the data. Then there is no browser.
        if data_folder(from).is_none_or(|folder| !same_folder(&folder, expected)) {
            return self.finish(Err(Failure::Unsafe));
        }
        let shared = self.clone();
        let created = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
            move |result, controller| {
                let controller = result.and(controller.ok_or_else(windows::core::Error::empty));
                let view = controller.and_then(|c| View::new(c, &shared));
                match view {
                    // When a start takes long, WebView2 lets Windows Explorer start the browser. It
                    // would outlive a crash of PoofPC, and closing would not wait for it.
                    Ok(view) if !view.is_family() => shared.replace(&view),
                    view => shared.finish(view.map_err(Failure::from)),
                }
                Ok(())
            },
        ));
        // SAFETY: the parent window lives as long as the app.
        if let Err(e) = unsafe { from.CreateCoreWebView2Controller(self.parent, &created) } {
            self.finish(Err(e.into()));
        }
    }

    /// Ends a browser that is not in the family. `update` starts the next one.
    fn replace(&self, view: &View) {
        for id in view.processes() {
            job::expect_end(id);
        }
        // SAFETY: called on the thread that created the controller.
        let _ = unsafe { view.controller.Close() };
        if self.replacements.get() == REPLACEMENTS {
            return self.finish(Err(Failure::Outside));
        }
        self.replacements.set(self.replacements.get() + 1);
        self.leaving.set(Some(Instant::now()));
        (self.wake)(Duration::ZERO);
    }

    fn finish(&self, result: std::result::Result<View, Failure>) {
        let mut state = self.state.borrow_mut();
        match (result, &*state) {
            (Ok(view), State::Starting) => *state = State::Ready(view),
            (Err(failure), State::Starting) => *state = State::Failed(failure),
            // SAFETY: called on the thread that created the controller.
            (Ok(view), _) => _ = unsafe { view.controller.Close() },
            (Err(_), _) => {}
        }
        drop(state);
        self.note(Event::Ready);
    }
}

impl View {
    fn new(controller: ICoreWebView2Controller, shared: &Rc<Shared>) -> Result<Self> {
        // SAFETY: called on the thread that created the controller.
        let page = unsafe {
            controller.SetIsVisible(false)?;
            controller.CoreWebView2()?
        };
        let view = View {
            controller,
            page,
            placed: Cell::new(None),
        };
        view.restrict()?;
        view.block_addresses(shared)?;
        view.listen(shared)?;
        Ok(view)
    }

    /// The main process of the browser, which starts all the others.
    fn process(&self) -> Option<u32> {
        let mut id = 0;
        // SAFETY: a plain getter whose result outlives the call.
        unsafe { self.page.BrowserProcessId(&mut id) }.ok()?;
        Some(id)
    }

    fn is_family(&self) -> bool {
        self.process().is_some_and(job::is_family)
    }

    /// All processes of the browser.
    fn processes(&self) -> Vec<u32> {
        // SAFETY: plain getters whose results outlive the calls.
        let others = || unsafe {
            let from = self.page.cast::<ICoreWebView2_2>()?.Environment()?;
            let infos = from
                .cast::<ICoreWebView2Environment8>()?
                .GetProcessInfos()?;
            let (mut count, mut ids) = (0, Vec::new());
            infos.Count(&mut count)?;
            for i in 0..count {
                let mut id = 0;
                infos.GetValueAtIndex(i)?.ProcessId(&mut id)?;
                ids.push(id as u32);
            }
            Ok::<_, windows::core::Error>(ids)
        };
        let others = others().unwrap_or_default();
        self.process().into_iter().chain(others).collect()
    }

    /// Turns off everything a throwaway browser must not do. An engine that refuses is not used.
    fn restrict(&self) -> Result<()> {
        // SAFETY: plain setters on the thread that created the controller.
        unsafe {
            let settings: ICoreWebView2Settings4 = self.page.Settings()?.cast()?;
            settings.SetIsPasswordAutosaveEnabled(false)?;
            settings.SetIsGeneralAutofillEnabled(false)?;
            settings.SetAreDevToolsEnabled(false)?;
            settings.SetAreHostObjectsAllowed(false)?;
            settings.SetIsWebMessageEnabled(false)?;
            // Among them are Ctrl+S and Ctrl+P, which can write files outside the session.
            settings.SetAreBrowserAcceleratorKeysEnabled(false)?;
            let controller: ICoreWebView2Controller4 = self.controller.cast()?;
            controller.SetAllowExternalDrop(false)?;

            let mut token = 0;
            let deny = PermissionRequestedEventHandler::create(Box::new(|_, args| {
                args.map_or(Ok(()), |a| a.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY))
            }));
            self.page.add_PermissionRequested(&deny, &mut token)?;
            let deny = ScreenCaptureStartingEventHandler::create(Box::new(|_, args| {
                args.map_or(Ok(()), |a| a.SetCancel(true))
            }));
            let page: ICoreWebView2_27 = self.page.cast()?;
            page.add_ScreenCaptureStarting(&deny, &mut token)?;
            let menu = ContextMenuRequestedEventHandler::create(Box::new(|_, args| {
                args.map_or(Ok(()), |a| trim_menu(&a.MenuItems()?))
            }));
            page.add_ContextMenuRequested(&menu, &mut token)
        }
    }

    fn block_addresses(&self, shared: &Rc<Shared>) -> Result<()> {
        let mut token = 0;
        // SAFETY: the callbacks run on this thread and only use the arguments they receive.
        unsafe {
            let shared_ = shared.clone();
            let starting = NavigationStartingEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                if may_open(&text(|t| args.Uri(t)), false) {
                    shared_.loading.set(true);
                    (shared_.wake)(Duration::ZERO);
                    return Ok(());
                }
                shared_.note(Event::Blocked);
                args.SetCancel(true)
            }));
            self.page.add_NavigationStarting(&starting, &mut token)?;

            let starting = NavigationStartingEventHandler::create(Box::new(|_, args| {
                let Some(args) = args else { return Ok(()) };
                args.SetCancel(!may_open(&text(|t| args.Uri(t)), true))
            }));
            self.page
                .add_FrameNavigationStarting(&starting, &mut token)?;

            let shared_ = shared.clone();
            let other_program =
                LaunchingExternalUriSchemeEventHandler::create(Box::new(move |_, args| {
                    shared_.note(Event::Blocked);
                    args.map_or(Ok(()), |a| a.SetCancel(true))
                }));
            let page: ICoreWebView2_18 = self.page.cast()?;
            page.add_LaunchingExternalUriScheme(&other_program, &mut token)?;

            let new_window = NewWindowRequestedEventHandler::create(Box::new(|page, args| {
                let (Some(page), Some(args)) = (page, args) else {
                    return Ok(());
                };
                args.SetHandled(true)?;
                let address = text(|t| args.Uri(t));
                if address == HOME {
                    return Ok(());
                }
                // `NavigationStarting` checks the address.
                let address = CoTaskMemPWSTR::from(address.as_str());
                page.Navigate(*address.as_ref().as_pcwstr())
            }));
            self.page.add_NewWindowRequested(&new_window, &mut token)
        }
    }

    fn listen(&self, shared: &Rc<Shared>) -> Result<()> {
        let mut token = 0;
        // Makes a callback that only asks for a look at the page.
        macro_rules! look {
            ($handler:ident) => {{
                let shared = shared.clone();
                $handler::create(Box::new(move |_, _| {
                    (shared.wake)(Duration::ZERO);
                    Ok(())
                }))
            }};
        }
        // SAFETY: the callbacks run on this thread and only use the arguments they receive.
        unsafe {
            let page = &self.page;
            page.add_SourceChanged(&look!(SourceChangedEventHandler), &mut token)?;
            page.add_HistoryChanged(&look!(HistoryChangedEventHandler), &mut token)?;
            page.add_DocumentTitleChanged(&look!(DocumentTitleChangedEventHandler), &mut token)?;

            let shared_ = shared.clone();
            let completed = NavigationCompletedEventHandler::create(Box::new(move |_, _| {
                shared_.loading.set(false);
                (shared_.wake)(Duration::ZERO);
                Ok(())
            }));
            page.add_NavigationCompleted(&completed, &mut token)?;

            let shared_ = shared.clone();
            let failed = ProcessFailedEventHandler::create(Box::new(move |_, args| {
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED;
                args.map_or(Ok(()), |a| a.ProcessFailedKind(&mut kind))?;
                // The engine replaces its other processes by itself.
                if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED {
                    shared_.state.replace(State::Failed(Failure::Crashed));
                    (shared_.wake)(Duration::ZERO);
                }
                Ok(())
            }));
            page.add_ProcessFailed(&failed, &mut token)?;

            let shared_ = shared.clone();
            let focused = FocusChangedEventHandler::create(Box::new(move |_, _| {
                shared_.note(Event::Focused);
                Ok(())
            }));
            self.controller.add_GotFocus(&focused, &mut token)?;

            let (shared_, page_) = (shared.clone(), page.clone());
            let key = AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                handle_key(&args, &page_, &shared_)
            }));
            self.controller
                .add_AcceleratorKeyPressed(&key, &mut token)?;

            let shared_ = shared.clone();
            let download = DownloadStartingEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let download = Download::new(args, &shared_)?;
                shared_.note(Event::Download(download));
                Ok(())
            }));
            let page: ICoreWebView2_4 = page.cast()?;
            page.add_DownloadStarting(&download, &mut token)
        }
    }
}

/// The browser shortcuts that remain. Copy, paste and the like always work.
unsafe fn handle_key(
    args: &ICoreWebView2AcceleratorKeyPressedEventArgs,
    page: &ICoreWebView2,
    shared: &Shared,
) -> Result<()> {
    // SAFETY: the caller passes live objects of this thread.
    unsafe {
        let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
        let mut key = 0;
        args.KeyEventKind(&mut kind)?;
        args.VirtualKey(&mut key)?;
        if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
            && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN
        {
            return Ok(());
        }
        let held = |key: u16| GetKeyState(i32::from(key)) < 0;
        let letter = char::from_u32(key).unwrap_or_default();
        match (held(VK_CONTROL), held(VK_MENU), key as u16) {
            (false, false, VK_F5) => page.Reload()?,
            (true, false, _) if letter == 'R' => page.Reload()?,
            (false, true, VK_LEFT) => page.GoBack()?,
            (false, true, VK_RIGHT) => page.GoForward()?,
            (false, false, VK_F6) => shared.note(Event::WantsAddress),
            (true, false, _) if letter == 'L' => shared.note(Event::WantsAddress),
            (false, true, _) if letter == 'D' => shared.note(Event::WantsAddress),
            _ => return Ok(()),
        }
        args.SetHandled(true)
    }
}

/// Keeps only harmless entries. Others open windows of their own or save files anywhere.
unsafe fn trim_menu(items: &ICoreWebView2ContextMenuItemCollection) -> Result<()> {
    const KEPT: &[&str] = &[
        "back",
        "forward",
        "reload",
        "undo",
        "redo",
        "cut",
        "copy",
        "paste",
        "pasteAndMatchStyle",
        "selectAll",
        "copyLinkLocation",
        "copyImage",
        "copyImageLocation",
        "copyVideoFrame",
    ];
    // SAFETY: the caller passes a live object of this thread.
    unsafe {
        let mut count = 0;
        items.Count(&mut count)?;
        // From the end, so that a separator is kept only between two kept groups.
        let mut separator_fits = false;
        for i in (0..count).rev() {
            let item = items.GetValueAtIndex(i)?;
            let mut kind = COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND::default();
            item.Kind(&mut kind)?;
            let separator = kind == COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR;
            let keep = if separator {
                separator_fits && i > 0
            } else {
                KEPT.contains(&text(|t| item.Name(t)).as_str())
            };
            if keep {
                separator_fits = !separator;
            } else {
                items.RemoveValueAtIndex(i)?;
            }
        }
        Ok(())
    }
}

/// A file that a page wants to save. Nothing is written until `save_to`.
pub struct Download {
    operation: ICoreWebView2DownloadOperation,
    waiting: Option<(
        ICoreWebView2DownloadStartingEventArgs,
        ICoreWebView2Deferral,
    )>,
    /// The name that the website proposes. It can be anything.
    pub suggested: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    Running { received: u64, total: Option<u64> },
    Done,
    Cancelled,
    Failed,
}

impl Download {
    fn new(args: ICoreWebView2DownloadStartingEventArgs, shared: &Rc<Shared>) -> Result<Self> {
        // SAFETY: called with live objects of this thread.
        unsafe {
            args.SetHandled(true)?;
            let operation = args.DownloadOperation()?;
            let mut token = 0;
            let shared_ = shared.clone();
            let progress = BytesReceivedChangedEventHandler::create(Box::new(move |_, _| {
                (shared_.wake)(Duration::from_millis(33));
                Ok(())
            }));
            operation.add_BytesReceivedChanged(&progress, &mut token)?;
            let shared_ = shared.clone();
            let state = StateChangedEventHandler::create(Box::new(move |_, _| {
                (shared_.wake)(Duration::ZERO);
                Ok(())
            }));
            operation.add_StateChanged(&state, &mut token)?;
            let suggested = text(|t| args.ResultFilePath(t));
            let deferral = args.GetDeferral()?;
            Ok(Download {
                operation,
                waiting: Some((args, deferral)),
                suggested,
            })
        }
    }

    /// Lets the download continue into this file, or refuses it.
    pub fn save_to(&mut self, file: Option<&Path>) {
        let Some((args, deferral)) = self.waiting.take() else {
            return;
        };
        // SAFETY: the path outlives the call.
        unsafe {
            let accepted = file.is_some_and(|file| {
                let file = CoTaskMemPWSTR::from(plain(file).to_string_lossy().as_ref());
                args.SetResultFilePath(*file.as_ref().as_pcwstr()).is_ok()
            });
            let _ = args.SetCancel(!accepted);
            let _ = deferral.Complete();
        }
    }

    pub fn cancel(&mut self) {
        self.save_to(None);
        // SAFETY: no arguments.
        let _ = unsafe { self.operation.Cancel() };
    }

    pub fn progress(&self) -> Progress {
        let mut state = COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED;
        let mut reason = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON::default();
        let (mut received, mut total) = (0, -1);
        // SAFETY: the results outlive the calls. After an error the default values count.
        unsafe {
            let _ = self.operation.State(&mut state);
            let _ = self.operation.InterruptReason(&mut reason);
            let _ = self.operation.BytesReceived(&mut received);
            let _ = self.operation.TotalBytesToReceive(&mut total);
        }
        if state == COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED {
            Progress::Done
        } else if state == COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS {
            Progress::Running {
                received: received.max(0) as u64,
                total: u64::try_from(total).ok().filter(|t| *t > 0),
            }
        } else if reason == COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_CANCELED {
            Progress::Cancelled
        } else {
            Progress::Failed
        }
    }
}

fn data_folder(environment: &ICoreWebView2Environment) -> Option<PathBuf> {
    let environment: ICoreWebView2Environment7 = environment.cast().ok()?;
    // SAFETY: a plain getter.
    Some(text(|t| unsafe { environment.UserDataFolder(t) }).into())
}

fn same_folder(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// WebView2 does not accept the `\\?\` form.
fn plain(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => path.to_owned(),
    }
}

/// Delivers waiting window messages, and with them WebView2's callbacks.
pub fn handle_messages() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
    };
    // SAFETY: `message` is a plain struct that outlives the calls.
    unsafe {
        let mut message: MSG = std::mem::zeroed();
        while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}
