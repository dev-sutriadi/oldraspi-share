//! What the window shows: the folder, one box for each way of sharing, and a QR code.

use crate::{samba, Cmd};
use qrcodegen::{QrCode, QrCodeEcc};
use ruztpi_ui::draw::{button, Canvas, Fonts, Rect, DARK, FACE, HILITE, LIGHT, SHADOW};
use ruztpi_ui::tr;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

pub const W: i32 = 480;
pub const H: i32 = 372;
const BAD: u32 = 0x9c1030;

/// A button that was drawn: its command and place in the list.
#[derive(Clone, Copy, PartialEq)]
pub struct Click(pub Cmd);

pub struct Info<'a> {
    pub folder: &'a Path,
    pub addresses: &'a [Ipv4Addr],
    /// Port and PIN while the web page is on.
    pub web: Option<(u16, &'a str)>,
    pub samba: bool,
    pub samba_folder: Option<PathBuf>,
    pub password: &'a str,
    pub working: bool,
    pub held: Option<Click>,
}

pub struct View {
    pub fonts: Fonts,
    hits: Vec<(Rect, Click)>,
}

/// The border and title of a box shown over the window.
pub fn frame(c: &mut Canvas, f: &mut Fonts, r: Rect, title: &str) {
    let outer = Rect::new(r.x - 3, r.y - 21, r.w + 6, r.h + 24);
    c.fill(outer, FACE);
    c.raised(outer);
    c.fill(Rect::new(r.x, r.y - 18, r.w, 16), HILITE);
    f.text(c, r.x + 4, r.y - 17, title, LIGHT);
}

fn group(c: &mut Canvas, f: &mut Fonts, r: Rect, title: &str) {
    c.sunken(Rect::new(r.x, r.y + 7, r.w, r.h - 7));
    let w = f.width(title);
    c.fill(Rect::new(r.x + 8, r.y, w + 8, 14), FACE);
    f.text(c, r.x + 12, r.y, title, DARK);
}

fn qr(c: &mut Canvas, x: i32, y: i32, text: &str) {
    let Ok(code) = QrCode::encode_text(text, QrCodeEcc::Low) else { return };
    let n = code.size();
    let dot = (112 / (n + 4)).max(2);
    let side = (n + 4) * dot;
    c.fill(Rect::new(x, y, side, side), LIGHT);
    for j in 0..n {
        for i in 0..n {
            if code.get_module(i, j) {
                c.fill(Rect::new(x + (i + 2) * dot, y + (j + 2) * dot, dot, dot), DARK);
            }
        }
    }
}

impl View {
    pub fn new(fonts: Fonts) -> Self {
        View { fonts, hits: Vec::new() }
    }

    pub fn at(&self, x: i32, y: i32) -> Option<Click> {
        self.hits.iter().find(|h| h.0.contains(x, y)).map(|h| h.1)
    }

    fn button(&mut self, c: &mut Canvas, r: Rect, text: &str, cmd: Cmd, held: Option<Click>) {
        button(c, &mut self.fonts, r, text, held == Some(Click(cmd)));
        self.hits.push((r, Click(cmd)));
    }

    fn line(&mut self, c: &mut Canvas, x: i32, y: i32, max: i32, text: &str, color: u32) {
        let text = self.fonts.fit(text, max);
        self.fonts.text(c, x, y, &text, color);
    }

    /// A label and, in a white box, something to type on the other device.
    fn value(&mut self, c: &mut Canvas, y: i32, label: &str, value: &str) {
        self.fonts.text(c, 20, y + 3, label, DARK);
        let r = Rect::new(108, y, 226, 20);
        c.field(r, LIGHT);
        self.line(c, r.x + 6, r.y + 3, r.w - 10, value, DARK);
    }

    pub fn draw(&mut self, c: &mut Canvas, i: &Info) {
        self.hits.clear();
        c.fill(Rect::new(0, 0, W, H), FACE);
        self.fonts.text(c, 10, 29, tr("Folder:", "Folder:"), DARK);
        let field = Rect::new(58, 25, 326, 22);
        c.field(field, LIGHT);
        let folder = self.fonts.tail(&i.folder.to_string_lossy(), field.w - 12);
        self.fonts.text(c, field.x + 6, field.y + 4, &folder, DARK);
        self.button(c, Rect::new(392, 24, 80, 24), tr("Ganti...", "Change..."), Cmd::Choose, i.held);

        let address = i.addresses.first();
        let offline = tr("Belum tersambung ke jaringan.", "Not connected to a network.");

        group(
            c,
            &mut self.fonts,
            Rect::new(8, 54, 464, 156),
            tr("Lewat browser (ponsel dan PC)", "Through a browser (phones and PCs)"),
        );
        match (i.web, address) {
            (Some((port, pin)), Some(ip)) => {
                self.line(
                    c,
                    20,
                    76,
                    320,
                    tr("Buka alamat ini, atau pindai kodenya:", "Open this address, or scan the code:"),
                    DARK,
                );
                let url = format!("http://{ip}:{port}");
                self.value(c, 96, tr("Alamat", "Address"), &url);
                self.value(c, 120, "PIN", &format!("{} {}", &pin[..3], &pin[3..]));
                qr(c, 350, 76, &format!("{url}/?pin={pin}"));
                self.line(
                    c,
                    20,
                    148,
                    320,
                    tr("Mati bila jendela ini ditutup.", "Stops when this window closes."),
                    SHADOW,
                );
            }
            (Some(_), None) => self.line(c, 20, 76, 440, offline, BAD),
            (None, _) => {
                self.line(c, 20, 76, 440, tr("Mati.", "Off."), DARK);
                self.line(
                    c,
                    20,
                    96,
                    440,
                    tr(
                        "Buka folder ini dari browser ponsel atau PC, tanpa memasang apa pun.",
                        "Open this folder from any browser, with nothing to install.",
                    ),
                    DARK,
                );
                self.line(
                    c,
                    20,
                    112,
                    440,
                    tr(
                        "Lalu lintasnya tidak disandikan: pakai di jaringan rumah saja.",
                        "The traffic is not encrypted: use it on your home network only.",
                    ),
                    DARK,
                );
            }
        }
        let text = if i.web.is_some() { tr("Matikan", "Turn off") } else { tr("Nyalakan", "Turn on") };
        self.button(c, Rect::new(20, 176, 96, 24), text, Cmd::Web, i.held);

        group(
            c,
            &mut self.fonts,
            Rect::new(8, 216, 464, 132),
            tr("Folder jaringan Windows (Samba)", "Windows network folder (Samba)"),
        );
        if i.working {
            self.line(
                c,
                20,
                240,
                440,
                tr(
                    "Sedang bekerja. Memasang Samba pertama kali makan waktu beberapa menit.",
                    "Working. Installing Samba the first time takes a few minutes.",
                ),
                DARK,
            );
        } else if i.samba {
            match address {
                Some(ip) => {
                    self.value(c, 236, tr("Di Windows", "In Windows"), &format!("\\\\{ip}\\{}", samba::SHARE));
                    let user = std::env::var("USER").unwrap_or_default();
                    self.value(c, 260, tr("Pengguna", "User"), &user);
                    self.value(c, 284, tr("Kata sandi", "Password"), i.password);
                }
                None => self.line(c, 20, 240, 440, offline, BAD),
            }
            if i.samba_folder.as_deref().is_some_and(|p| p != i.folder) {
                self.line(c, 342, 240, 124, tr("Masih folder lama", "Still the old folder"), BAD);
            }
        } else {
            self.line(c, 20, 240, 440, tr("Mati.", "Off."), DARK);
            self.line(
                c,
                20,
                260,
                440,
                tr(
                    "Folder ini muncul di Windows Explorer. Perlu kata sandi admin.",
                    "This folder appears in Windows Explorer. Needs the administrator password.",
                ),
                DARK,
            );
            if !samba::installed() {
                self.line(
                    c,
                    20,
                    276,
                    440,
                    tr(
                        "Pertama kali, Samba diunduh dulu (sekitar 60 MB, perlu internet).",
                        "The first time, Samba is downloaded (about 60 MB, needs internet).",
                    ),
                    DARK,
                );
            }
        }
        if !i.working {
            let text = if i.samba { tr("Matikan", "Turn off") } else { tr("Nyalakan", "Turn on") };
            self.button(c, Rect::new(20, 314, 96, 24), text, Cmd::Samba, i.held);
            if i.samba {
                self.line(
                    c,
                    126,
                    319,
                    340,
                    tr(
                        "Tetap menyala sampai dimatikan atau Pi dimulai ulang.",
                        "Stays on until turned off or the Pi restarts.",
                    ),
                    SHADOW,
                );
            }
        }
    }
}
