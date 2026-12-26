//! Ruztpi Berbagi: shares one folder with phones and PCs on the home network, through a web page
//! or as a Windows network folder. Both are off until the owner turns them on.

mod net;
mod ruztpi;
mod samba;
mod view;
mod web;
mod x;

use ruztpi_dialog::{sudo, FileDialog, MessageBox, Outcome, PasswordDialog, PasswordOutcome, Secret, HEIGHT, WIDTH};
use ruztpi_ui::draw::{Canvas, Fonts, Rect};
use ruztpi_ui::{tr, Chrome, Hit, Layout, State};
use std::io::Write;
use std::net::Ipv4Addr;
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};
use view::{Click, Info, View, H, W};
use x::{Res, X};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ConnectionExt as _, KeyButMask, KeyPressEvent, Mapping};
use x11rb::protocol::Event;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const PORT: u16 = 8080;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Cmd {
    Choose,
    Open,
    Quit,
    Web,
    Samba,
    NewPassword,
    About,
}

const fn item(cmd: Cmd, id: &'static str, en: &'static str, key: &'static str) -> ruztpi_ui::Item<Cmd> {
    Some((cmd, id, en, key))
}

static LAYOUT: Layout<Cmd> = Layout {
    menus: &[
        (
            "&Berkas",
            "&File",
            &[
                item(Cmd::Choose, "&Pilih folder...", "&Choose folder...", "Ctrl+O"),
                item(Cmd::Open, "&Buka folder", "&Open folder", ""),
                None,
                item(Cmd::Quit, "&Keluar", "&Quit", "Ctrl+Q"),
            ],
        ),
        (
            "Ber&bagi",
            "&Sharing",
            &[
                item(Cmd::Web, "Lewat &browser", "Through the &browser", "F2"),
                item(Cmd::Samba, "Folder jaringan &Windows", "&Windows network folder", "F3"),
                None,
                item(Cmd::NewPassword, "&Ganti kata sandi Windows", "&New Windows password", ""),
            ],
        ),
        ("&Bantuan", "&Help", &[item(Cmd::About, "&Tentang", "&About", "F1")]),
    ],
    tools: &[],
    icon: |_| &[],
    color: |_| None,
    hint: |_| "",
    fields: &[],
};

struct Flags {
    web: bool,
    samba: bool,
    working: bool,
}

impl State<Cmd> for Flags {
    fn enabled(&self, c: Cmd) -> bool {
        !(self.working && matches!(c, Cmd::Samba | Cmd::NewPassword))
    }
    fn checked(&self, c: Cmd) -> bool {
        match c {
            Cmd::Web => self.web,
            Cmd::Samba => self.samba,
            _ => false,
        }
    }
    fn toolbar(&self) -> bool {
        false
    }
    fn status_bar(&self) -> bool {
        true
    }
}

/// A box shown on top of the window.
enum Modal {
    Message(MessageBox),
    Folder(Box<FileDialog>),
    Password(PasswordDialog, Change),
}

impl Modal {
    fn size(&self) -> (i32, i32) {
        match self {
            Modal::Message(m) => m.size(),
            Modal::Folder(_) => (WIDTH, HEIGHT),
            Modal::Password(p, _) => p.size(),
        }
    }
    fn title(&self) -> &str {
        match self {
            Modal::Message(m) => m.title(),
            Modal::Folder(f) => f.title(),
            Modal::Password(p, _) => p.title(),
        }
    }
    /// Where the box is in the window.
    fn at(&self) -> Rect {
        let (w, h) = self.size();
        Rect::new((W - w) / 2, (H - h) / 2 + 8, w, h)
    }
}

/// What the administrator password is asked for.
#[derive(Clone, Copy, PartialEq)]
enum Change {
    On,
    Off,
}

enum Done {
    Ok(Change),
    WrongPassword(Change),
    Failed(String),
}

/// What sudo says when the password was wrong, as opposed to an account that may not use it.
fn wrong_password(err: &str) -> bool {
    let e = err.to_lowercase();
    ["incorrect password", "incorrect authentication", "authentication failed", "try again"]
        .iter()
        .any(|w| e.contains(w))
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| "/".into(), PathBuf::from)
}

fn config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map_or_else(|| home().join(".config"), PathBuf::from)
        .join("rshare")
}

/// Writes a small settings file that only the owner can read.
fn save(name: &str, text: &str) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let dir = config_dir();
    std::fs::create_dir_all(&dir)?;
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(dir.join(name))?;
    f.write_all(text.as_bytes())
}

fn load(name: &str) -> Option<String> {
    let s = std::fs::read_to_string(config_dir().join(name)).ok()?;
    let s = s.trim_end_matches('\n');
    (!s.is_empty()).then(|| s.to_string())
}

/// Ten letters and digits that cannot be mistaken for one another when read off the screen.
fn new_password() -> std::io::Result<String> {
    const SET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    Ok(net::random(10)?.iter().map(|&b| SET[usize::from(b) % SET.len()] as char).collect())
}

struct App {
    folder: PathBuf,
    password: String,
    web: Option<web::Server>,
    samba_on: bool,
    addresses: Vec<Ipv4Addr>,
    modal: Option<Modal>,
    working: Option<Receiver<Done>>,
    /// A button held down.
    held: Option<Click>,
    chrome: Chrome<Cmd>,
    view: View,
    quit: bool,
}

impl App {
    fn new(mut view: View) -> Self {
        let folder = load("folder").map_or_else(|| home().join("Berbagi"), PathBuf::from);
        let password = load("samba-password").unwrap_or_else(|| new_password().unwrap_or_default());
        let mut app = App {
            folder,
            password,
            web: None,
            samba_on: false,
            addresses: Vec::new(),
            modal: None,
            working: None,
            held: None,
            chrome: Chrome::new(&LAYOUT, &mut view.fonts),
            view,
            quit: false,
        };
        app.refresh();
        app
    }

    fn refresh(&mut self) {
        self.addresses = net::addresses();
        self.samba_on = samba::running() && samba::folder().is_some();
    }

    fn flags(&self) -> Flags {
        Flags { web: self.web.is_some(), samba: self.samba_on, working: self.working.is_some() }
    }

    fn say(&mut self, title: &str, text: &str) {
        self.modal = Some(Modal::Message(MessageBox::message(title, text)));
    }

    fn error(&mut self, text: &str) {
        self.say(tr("Berbagi", "Share"), text);
    }

    /// Makes the shared folder if it is not there yet.
    fn ready_folder(&mut self) -> bool {
        match std::fs::create_dir_all(&self.folder) {
            Ok(()) => true,
            Err(e) => {
                self.error(&format!("{}: {e}", self.folder.display()));
                false
            }
        }
    }

    fn choose_folder(&mut self, folder: PathBuf) {
        let folder = folder.canonicalize().unwrap_or(folder);
        if !samba::folder_ok(&folder, &home()) {
            return self.error(tr(
                "Pilih folder di dalam folder rumah atau di flashdisk, bukan folder rumah seluruhnya atau folder tersembunyi.",
                "Choose a folder inside your home folder or on a USB drive, not the whole home folder or a hidden one.",
            ));
        }
        self.folder = folder;
        if let Err(e) = save("folder", &self.folder.to_string_lossy()) {
            return self.error(&e.to_string());
        }
        if let Some(web) = &self.web {
            web.set_root(&self.folder);
        }
        if self.samba_on && samba::folder().as_deref() != Some(&self.folder) {
            self.error(tr(
                "Folder Windows masih memakai folder lama. Matikan lalu nyalakan lagi untuk memindahkannya.",
                "The Windows folder still shows the old one. Turn it off and on again to move it.",
            ));
        }
    }

    fn run(&mut self, cmd: Cmd) {
        if !self.flags().enabled(cmd) {
            return;
        }
        match cmd {
            Cmd::Quit => self.quit = true,
            Cmd::Choose => {
                let start = if self.folder.is_dir() { self.folder.clone() } else { home() };
                self.modal = Some(Modal::Folder(Box::new(FileDialog::folder(start))));
            }
            Cmd::Open => {
                if self.ready_folder() {
                    match Command::new("rfm").arg(&self.folder).spawn() {
                        Ok(mut c) => drop(std::thread::spawn(move || c.wait())),
                        Err(e) => self.error(&format!("rfm: {e}")),
                    }
                }
            }
            Cmd::Web => {
                if self.web.take().is_none() && self.ready_folder() {
                    match web::Server::start(&self.folder, PORT) {
                        Ok(s) => self.web = Some(s),
                        Err(e) => self.error(&e.to_string()),
                    }
                }
                self.refresh();
            }
            Cmd::Samba => {
                self.refresh();
                if self.samba_on {
                    self.ask(Change::Off, false);
                } else if self.ready_folder() {
                    self.ask(Change::On, false);
                }
            }
            Cmd::NewPassword => match new_password() {
                Ok(p) => {
                    self.password = p;
                    if let Err(e) = save("samba-password", &self.password) {
                        self.error(&e.to_string());
                    } else if self.samba_on {
                        // The server has to be told, which also asks for the administrator.
                        self.ask(Change::On, false);
                    }
                }
                Err(e) => self.error(&e.to_string()),
            },
            Cmd::About => {
                let version = format!("rshare {VERSION}");
                let lines = [
                    "Ruztpi Berbagi",
                    version.as_str(),
                    tr("Berbagi berkas di jaringan rumah", "File sharing on the home network"),
                ];
                self.modal =
                    Some(Modal::Message(MessageBox::about(tr("Tentang", "About"), &lines, &ruztpi::net_wm_icon())));
            }
        }
    }

    fn ask(&mut self, change: Change, again: bool) {
        let dialog = if again { PasswordDialog::wrong() } else { PasswordDialog::new() };
        self.modal = Some(Modal::Password(dialog, change));
    }

    /// Runs the helper as root in the background: installing Samba takes minutes on a Pi 1.
    fn apply(&mut self, change: Change, admin: Secret) {
        if let Err(e) = save("samba-password", &self.password) {
            return self.error(&e.to_string());
        }
        let (folder, password) = (self.folder.clone(), self.password.clone());
        let (tx, rx) = channel();
        self.working = Some(rx);
        std::thread::spawn(move || {
            let done = (|| -> std::io::Result<Done> {
                let mut c = sudo(&std::env::current_exe()?);
                c.arg("--helper");
                match change {
                    Change::On => c.arg("on").arg(&folder),
                    Change::Off => c.arg("off"),
                };
                let mut child = c.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn()?;
                if let Some(mut to) = child.stdin.take() {
                    let _ = admin.send(&mut to);
                    if change == Change::On {
                        let _ = writeln!(to, "{password}");
                    }
                }
                drop(admin);
                let out = child.wait_with_output()?;
                let text = String::from_utf8_lossy(&out.stderr).trim().to_string();
                Ok(match out.status.code() {
                    Some(0) => Done::Ok(change),
                    Some(samba::FAILED) => Done::Failed(text),
                    _ if wrong_password(&text) => Done::WrongPassword(change),
                    _ => Done::Failed(text),
                })
            })();
            let _ = tx.send(done.unwrap_or_else(|e| Done::Failed(e.to_string())));
        });
    }

    fn finished(&mut self) {
        let Some(done) = self.working.as_ref().and_then(|r| r.try_recv().ok()) else { return };
        self.working = None;
        self.refresh();
        match done {
            Done::Ok(Change::On) if !self.samba_on => {
                self.error(tr("Samba tidak mau menyala.", "Samba did not start."));
            }
            Done::Ok(_) => {}
            Done::WrongPassword(change) => self.ask(change, true),
            Done::Failed(text) => {
                let what = tr(
                    "Gagal. Untuk memasang Samba perlu internet.",
                    "It failed. Installing Samba needs the internet.",
                );
                self.error(&format!("{what}\n{text}"));
            }
        }
    }

    fn key(&mut self, sym: u32, ctrl: bool, alt: bool, shift: bool) {
        if let Some(mut modal) = self.modal.take() {
            let keep = match &mut modal {
                Modal::Message(m) => m.key(sym).is_none(),
                Modal::Folder(f) => match f.key_with(sym, ctrl || alt, shift) {
                    Outcome::Accept(path) => return self.choose_folder(path),
                    Outcome::Cancel => false,
                    Outcome::Stay => true,
                },
                Modal::Password(p, change) => match p.key(sym, ctrl) {
                    PasswordOutcome::Accept(secret) => return self.apply(*change, secret),
                    PasswordOutcome::Cancel => false,
                    PasswordOutcome::Stay => true,
                },
            };
            if keep {
                self.modal = Some(modal);
            }
            return;
        }
        let flags = self.flags();
        match self.chrome.key(&flags, sym, alt) {
            Hit::Run(cmd) => return self.run(cmd),
            Hit::Used => return,
            Hit::Outside => {}
        }
        match sym {
            0xffbe => self.run(Cmd::About),
            0xffbf => self.run(Cmd::Web),
            0xffc0 => self.run(Cmd::Samba),
            0x6f if ctrl => self.run(Cmd::Choose),
            0x71 if ctrl => self.run(Cmd::Quit),
            _ => {}
        }
    }

    fn press(&mut self, x: i32, y: i32, double: bool) {
        if let Some(modal) = &mut self.modal {
            let at = modal.at();
            let (x, y) = (x - at.x, y - at.y);
            match modal {
                Modal::Message(m) => m.press(x, y),
                Modal::Folder(f) => drop(f.press(x, y, double)),
                Modal::Password(p, _) => p.press(x, y),
            }
            return;
        }
        let flags = self.flags();
        if self.chrome.press(&mut self.view.fonts, &flags, W, x, y) == Hit::Outside {
            self.held = self.view.at(x, y);
        }
    }

    fn release(&mut self, x: i32, y: i32) {
        if let Some(mut modal) = self.modal.take() {
            let at = modal.at();
            let (x, y) = (x - at.x, y - at.y);
            let keep = match &mut modal {
                Modal::Message(m) => m.release(x, y).is_none(),
                Modal::Folder(f) => match f.release(x, y) {
                    Outcome::Accept(path) => return self.choose_folder(path),
                    Outcome::Cancel => false,
                    Outcome::Stay => true,
                },
                Modal::Password(p, change) => match p.release(x, y) {
                    PasswordOutcome::Accept(secret) => return self.apply(*change, secret),
                    PasswordOutcome::Cancel => false,
                    PasswordOutcome::Stay => true,
                },
            };
            if keep {
                self.modal = Some(modal);
            }
            return;
        }
        let flags = self.flags();
        match self.chrome.release(&mut self.view.fonts, &flags, W, x, y) {
            Hit::Run(cmd) => self.run(cmd),
            _ => {
                if let Some(held) = self.held.take().filter(|&h| self.view.at(x, y) == Some(h)) {
                    self.run(held.0);
                }
            }
        }
        self.held = None;
    }

    fn motion(&mut self, x: i32, y: i32) {
        match &mut self.modal {
            Some(Modal::Folder(f)) => {
                let at = Rect::new((W - WIDTH) / 2, (H - HEIGHT) / 2 + 8, WIDTH, HEIGHT);
                f.motion(x - at.x, y - at.y);
            }
            Some(_) => {}
            None => {
                let flags = self.flags();
                self.chrome.motion(&mut self.view.fonts, &flags, W, x, y);
            }
        }
    }

    fn draw(&mut self, c: &mut Canvas) {
        let info = Info {
            folder: &self.folder,
            addresses: &self.addresses,
            web: self.web.as_ref().map(|w| (w.port, w.pin())),
            samba: self.samba_on,
            samba_folder: samba::folder(),
            password: &self.password,
            working: self.working.is_some(),
            held: self.held,
        };
        self.view.draw(c, &info);
        let status = match &self.web {
            Some(w) if !w.last().is_empty() => w.last(),
            _ if self.working.is_some() => tr("Sedang bekerja, tunggu...", "Working, please wait...").to_string(),
            Some(_) => tr("Menunggu ponsel atau PC...", "Waiting for a phone or PC...").to_string(),
            None => tr("Siap", "Ready").to_string(),
        };
        let flags = self.flags();
        self.chrome.draw(c, &mut self.view.fonts, &flags, &[&status]);
        if let Some(modal) = &mut self.modal {
            let at = modal.at();
            let title = modal.title().to_string();
            view::frame(c, &mut self.view.fonts, at, &title);
            let px = match modal {
                Modal::Message(m) => m.render(),
                Modal::Folder(f) => f.render(),
                Modal::Password(p, _) => p.render(),
            };
            c.blit(at, px);
        }
    }
}

/// The plain and shifted symbols of the keys.
struct Keys {
    first: u8,
    symbols: Vec<[u32; 2]>,
}

impl Keys {
    fn load(x: &X) -> Res<Self> {
        let setup = x.conn.setup();
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        let map = x.conn.get_keyboard_mapping(min, max - min + 1)?.reply()?;
        let symbols = map
            .keysyms
            .chunks(usize::from(map.keysyms_per_keycode).max(1))
            .map(|c| [c[0], c.get(1).copied().filter(|&s| s != 0).unwrap_or(c[0])])
            .collect();
        Ok(Keys { first: min, symbols })
    }

    /// Key symbol of a key press. Keypad keys become their ordinary counterparts.
    fn symbol(&self, e: &KeyPressEvent) -> u32 {
        let has = |m: KeyButMask| u16::from(e.state) & u16::from(m) != 0;
        let index = usize::from(e.detail.saturating_sub(self.first));
        let [plain, shifted] = self.symbols.get(index).copied().unwrap_or([0, 0]);
        let keypad = (0xff80..=0xffbf).contains(&plain) && plain < 0xffbe;
        let shift = has(KeyButMask::SHIFT) != (keypad && has(KeyButMask::MOD2));
        let letter = (0x61..=0x7a).contains(&plain);
        let symbol = if letter && has(KeyButMask::LOCK) != shift {
            plain - 0x20
        } else if shift && !letter {
            shifted
        } else {
            plain
        };
        match symbol {
            0xff8d => 0xff0d,
            0xff96..=0xff99 => symbol - 0xff96 + 0xff51,
            0xffaa..=0xffb9 => symbol - 0xff80,
            _ => symbol,
        }
    }
}

/// Sleeps until the server has something to say, or for `ms` milliseconds.
fn wait(x: &X, ms: i32) {
    let mut fd = libc::pollfd { fd: x.conn.stream().as_raw_fd(), events: libc::POLLIN, revents: 0 };
    // SAFETY: one valid pollfd; an interrupted call only means another turn of the loop.
    unsafe { libc::poll(&mut fd, 1, ms) };
}

fn run() -> Res<()> {
    let x = X::open()?;
    let mut app = App::new(View::new(Fonts::load()));
    let title = tr("Ruztpi Berbagi", "Ruztpi Share");
    let win = x.window((W, H), title, &ruztpi::net_wm_icon())?;
    let mut keys = Keys::load(&x)?;
    let mut canvas = Canvas::new(W, H);
    let mut shown: Option<Canvas> = None;
    let mut refreshed = Instant::now();
    let mut clicked: Option<(u32, i16, i16)> = None;
    while !app.quit {
        app.draw(&mut canvas);
        let changed = match &shown {
            Some(old) => canvas.changed(old),
            None => Some(Rect::new(0, 0, W, H)),
        };
        if let Some(r) = changed {
            x.put(win, &canvas, r)?;
            shown = Some(canvas.clone());
        }
        x.conn.flush()?;
        let mut event = x.conn.poll_for_event()?;
        if event.is_none() {
            // Idle, the screen only has to notice a new address or a server that stopped.
            let pause = if app.working.is_some() || app.web.is_some() { 500 } else { 5000 };
            wait(&x, pause);
            event = x.conn.poll_for_event()?;
        }
        while let Some(ev) = event {
            match ev {
                Event::Expose(e) if e.count == 0 => shown = None,
                Event::MappingNotify(e) if e.request != Mapping::POINTER => keys = Keys::load(&x)?,
                Event::ClientMessage(e) if e.data.as_data32()[0] == x.a.WM_DELETE_WINDOW => app.quit = true,
                Event::KeyPress(e) => {
                    let has = |m: KeyButMask| u16::from(e.state) & u16::from(m) != 0;
                    let (ctrl, alt) = (has(KeyButMask::CONTROL), has(KeyButMask::MOD1));
                    app.key(keys.symbol(&e), ctrl, alt, has(KeyButMask::SHIFT));
                }
                Event::ButtonPress(e) if e.detail == 1 => {
                    let double = clicked.is_some_and(|(t, px, py)| {
                        e.time.wrapping_sub(t) < 400 && (px - e.event_x).abs() < 4 && (py - e.event_y).abs() < 4
                    });
                    clicked = (!double).then_some((e.time, e.event_x, e.event_y));
                    app.press(e.event_x.into(), e.event_y.into(), double);
                }
                Event::ButtonPress(e) if matches!(e.detail, 4 | 5) => {
                    if let Some(Modal::Folder(f)) = &mut app.modal {
                        f.wheel(e.detail == 5);
                    }
                }
                Event::ButtonRelease(e) if e.detail == 1 => app.release(e.event_x.into(), e.event_y.into()),
                Event::MotionNotify(e) => app.motion(e.event_x.into(), e.event_y.into()),
                _ => {}
            }
            event = x.conn.poll_for_event()?;
        }
        app.finished();
        if refreshed.elapsed() >= Duration::from_secs(5) {
            refreshed = Instant::now();
            app.refresh();
        }
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--version") => println!("rshare {VERSION}"),
        Some("--helper") => std::process::exit(samba::helper(&args[1..])),
        _ => {
            if let Err(e) = run() {
                eprintln!("rshare: {e}");
                std::process::exit(1);
            }
        }
    }
}
