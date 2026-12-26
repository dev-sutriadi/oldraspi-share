//! The web page for phones and PCs: a small HTTP server that lists one folder, sends files out of it
//! and takes files into it. Nothing outside that folder is reachable, nothing is overwritten or
//! deleted, and every request after the PIN carries a random cookie.

use crate::net::{local_peer, random};
use ruztpi_ui::tr;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Connections served at once; a Pi 1 has one core and a slow card.
const MAX_CLIENTS: usize = 8;
const MAX_HEAD: u64 = 16 * 1024;
/// Free space that an upload must leave on the card.
const SPARE: u64 = 50 * 1024 * 1024;
const TRIES: u32 = 5;

pub struct Shared {
    root: Mutex<PathBuf>,
    pub pin: String,
    token: String,
    stop: AtomicBool,
    clients: AtomicUsize,
    /// Wrong PINs since the last lock, how often it locked, and until when.
    guard: Mutex<(u32, u32, Option<Instant>)>,
    /// The latest thing that happened, for the status bar.
    last: Mutex<String>,
    open: Mutex<Vec<(u64, TcpStream)>>,
}

impl Shared {
    fn root(&self) -> PathBuf {
        lock(&self.root).clone()
    }
    fn say(&self, s: String) {
        *lock(&self.last) = s;
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Server {
    pub port: u16,
    shared: Arc<Shared>,
}

impl Server {
    /// Listens on the first free port from `port`, or on any free one when `port` is 0.
    pub fn start(root: &Path, port: u16) -> io::Result<Server> {
        let listener = (port..port.saturating_add(10))
            .find_map(|p| TcpListener::bind(("0.0.0.0", p)).ok())
            .ok_or_else(|| io::Error::new(io::ErrorKind::AddrInUse, "8080-8089"))?;
        let port = listener.local_addr()?.port();
        let r = random(20)?;
        let number = u32::from_le_bytes([r[0], r[1], r[2], r[3]]) % 1_000_000;
        let shared = Arc::new(Shared {
            root: Mutex::new(root.to_path_buf()),
            pin: format!("{number:06}"),
            token: r[4..].iter().map(|b| format!("{b:02x}")).collect(),
            stop: AtomicBool::new(false),
            clients: AtomicUsize::new(0),
            guard: Mutex::new((0, 0, None)),
            last: Mutex::new(String::new()),
            open: Mutex::new(Vec::new()),
        });
        let s = shared.clone();
        std::thread::spawn(move || accept(listener, s));
        Ok(Server { port, shared })
    }

    pub fn pin(&self) -> &str {
        &self.shared.pin
    }
    pub fn set_root(&self, root: &Path) {
        *lock(&self.shared.root) = root.to_path_buf();
    }
    pub fn last(&self) -> String {
        lock(&self.shared.last).clone()
    }
}

impl Drop for Server {
    /// Turning sharing off also cuts the transfers that are under way.
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        for (_, s) in lock(&self.shared.open).iter() {
            let _ = s.shutdown(Shutdown::Both);
        }
        // Wake the thread that waits in accept.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn accept(listener: TcpListener, shared: Arc<Shared>) {
    let mut id = 0;
    for stream in listener.incoming() {
        if shared.stop.load(Ordering::SeqCst) {
            return;
        }
        let Ok(stream) = stream else {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        };
        let Ok(peer) = stream.peer_addr() else { continue };
        if !local_peer(peer.ip()) || shared.clients.load(Ordering::SeqCst) >= MAX_CLIENTS {
            continue;
        }
        id += 1;
        if let Ok(copy) = stream.try_clone() {
            lock(&shared.open).push((id, copy));
        }
        shared.clients.fetch_add(1, Ordering::SeqCst);
        let s = shared.clone();
        let spawned = std::thread::Builder::new().stack_size(128 * 1024).spawn(move || {
            let _ = serve(stream, peer, &s);
            lock(&s.open).retain(|o| o.0 != id);
            s.clients.fetch_sub(1, Ordering::SeqCst);
        });
        if spawned.is_err() {
            shared.clients.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

struct Request {
    method: String,
    path: String,
    query: String,
    headers: Vec<(String, String)>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|h| h.0 == name).map(|h| h.1.as_str())
    }
    fn length(&self) -> Option<u64> {
        self.header("content-length")?.parse().ok()
    }
}

fn read_request(r: &mut impl BufRead) -> Option<Request> {
    let mut head = r.take(MAX_HEAD);
    let mut line = String::new();
    head.read_line(&mut line).ok()?;
    let mut words = line.split_whitespace();
    let method = words.next()?.to_string();
    let target = words.next()?.to_string();
    let mut headers = Vec::new();
    loop {
        let mut l = String::new();
        if head.read_line(&mut l).ok()? == 0 {
            return None;
        }
        let l = l.trim_end();
        if l.is_empty() {
            break;
        }
        let (k, v) = l.split_once(':')?;
        headers.push((k.to_ascii_lowercase(), v.trim().to_string()));
    }
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    Some(Request { method, path: path.to_string(), query: query.to_string(), headers })
}

fn decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn encode(s: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.~/".contains(&b);
    s.bytes().map(|b| if plain(b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// A name that may be listed, sent or received: one plain, visible file name.
pub fn name_ok(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 200
        && !n.starts_with('.')
        && !n.contains(['/', '\\'])
        && !n.chars().any(char::is_control)
}

/// The existing file or folder that `rel` names inside `root`. Hidden names, `..` and links
/// that lead outside are refused.
pub fn inside(root: &Path, rel: &str) -> Option<PathBuf> {
    let mut path = root.to_path_buf();
    for part in rel.split('/').filter(|p| !p.is_empty()) {
        if !name_ok(part) {
            return None;
        }
        path.push(part);
    }
    let real = path.canonicalize().ok()?;
    real.starts_with(root.canonicalize().ok()?).then_some(real)
}

/// `foto.jpg`, then `foto (2).jpg` and so on: what is there stays.
pub fn free_name(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if first.symlink_metadata().is_err() {
        return first;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    };
    let mut n = 2;
    loop {
        let p = dir.join(format!("{stem} ({n}){ext}"));
        if p.symlink_metadata().is_err() {
            return p;
        }
        n += 1;
    }
}

fn free_space(dir: &Path) -> Option<u64> {
    let c = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes()).ok()?;
    // SAFETY: a valid path and a zeroed structure for the answer.
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    let ok = unsafe { libc::statvfs(c.as_ptr(), &mut s) } == 0;
    // These fields differ in width between the targets.
    #[allow(clippy::unnecessary_cast)]
    ok.then(|| s.f_bavail as u64 * s.f_frsize as u64)
}

fn respond(w: &mut impl Write, status: &str, extra: &str, body: &str) -> io::Result<()> {
    write!(
        w,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n\
         Connection: close\r\n{extra}\r\n{body}",
        body.len()
    )
}

fn page(body: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=utf-8>\
         <meta name=viewport content=\"width=device-width,initial-scale=1\"><title>Ruztpi {}</title><style>\
         body{{font:16px sans-serif;margin:0;background:#ced7c5;color:#000}}\
         header{{background:#296931;color:#fff;padding:12px 16px;font-weight:bold}}main{{padding:12px 16px;max-width:640px}}\
         ul{{list-style:none;padding:0;background:#fff;border:1px solid #73866b}}li{{border-bottom:1px solid #ced7c5}}\
         li a{{display:flex;justify-content:space-between;gap:8px;padding:12px;color:#000;text-decoration:none;overflow-wrap:anywhere}}\
         small{{color:#55624f;white-space:nowrap}}input,button,.b{{font:inherit;padding:10px 14px;margin:4px 0}}\
         .b{{display:inline-block;background:#fff;border:1px solid #000;cursor:pointer}}progress{{width:100%}}\
         </style></head><body><header>Ruztpi {}</header><main>{body}</main></body></html>",
        tr("Berbagi", "Share"),
        tr("Berbagi", "Share"),
    )
}

fn login(note: &str) -> String {
    page(&format!(
        "<p>{}</p><form method=post action=/masuk><input name=pin inputmode=numeric autocomplete=off \
         maxlength=6 size=8 autofocus> <button>{}</button></form><p><b>{}</b></p>",
        tr("Ketik PIN yang tampil di layar Pi.", "Type the PIN shown on the Pi's screen."),
        tr("Masuk", "Enter"),
        escape(note),
    ))
}

fn size_text(n: u64) -> String {
    match n {
        0..=1023 => format!("{n} B"),
        1024..=1_048_575 => format!("{} KB", n / 1024),
        1_048_576..=1_073_741_823 => format!("{:.1} MB", n as f64 / 1_048_576.0),
        _ => format!("{:.1} GB", n as f64 / 1_073_741_824.0),
    }
}

const SCRIPT: &str = r#"<script>
const f=document.getElementById('f'),s=document.getElementById('s'),p=document.getElementById('p');
f.onchange=async()=>{p.hidden=false;let bad=[];for(const [i,x] of [...f.files].entries()){
s.textContent=(i+1)+'/'+f.files.length+' '+x.name;
await new Promise(done=>{const r=new XMLHttpRequest();r.open('PUT',f.dataset.to+encodeURIComponent(x.name));
r.upload.onprogress=e=>{p.max=e.total;p.value=e.loaded};
r.onload=()=>{if(r.status!=201)bad.push(x.name+': '+r.responseText);done()};
r.onerror=()=>{bad.push(x.name);done()};r.send(x)})}
if(bad.length){alert(bad.join('\n'))}location.reload()};
</script>"#;

fn listing(root: &Path, rel: &str) -> Option<String> {
    let dir = inside(root, rel)?;
    let mut items: Vec<(bool, String, u64)> = fs::read_dir(&dir)
        .ok()?
        .filter_map(|e| {
            let name = e.ok()?.file_name().into_string().ok()?;
            let child = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            let meta = fs::metadata(inside(root, &child)?).ok()?;
            (meta.is_dir() || meta.is_file()).then_some((meta.is_dir(), name, meta.len()))
        })
        .collect();
    items.sort_by_cached_key(|i| (!i.0, i.1.to_lowercase()));
    let base = if rel.is_empty() { String::new() } else { format!("{}/", encode(rel)) };
    let mut body = format!("<p><b>/{}</b></p>", escape(rel));
    body += &format!(
        "<label class=b>{}<input id=f type=file multiple hidden data-to=\"/u/{base}\"></label><div id=s></div>\
         <progress id=p hidden></progress><ul>",
        tr("Kirim berkas ke Pi", "Send files to the Pi")
    );
    if !rel.is_empty() {
        let up = rel.rsplit_once('/').map_or("", |p| p.0);
        body += &format!("<li><a href=\"/?d={}\">&#8617; ..</a></li>", encode(up));
    }
    for (is_dir, name, len) in &items {
        let link = format!("{base}{}", encode(name));
        body += &if *is_dir {
            format!("<li><a href=\"/?d={link}\"><span>&#128193; {}</span></a></li>", escape(name))
        } else {
            format!(
                "<li><a href=\"/f/{link}\" download><span>{}</span><small>{}</small></a></li>",
                escape(name),
                size_text(*len)
            )
        };
    }
    body += "</ul>";
    if items.is_empty() {
        body += tr("<p>Folder ini kosong.</p>", "<p>This folder is empty.</p>");
    }
    Some(page(&(body + SCRIPT)))
}

/// Checks a PIN, slowing down whoever guesses: five wrong ones lock for 30 seconds, then longer.
fn try_pin(s: &Shared, pin: &str) -> Result<bool, u64> {
    let mut g = lock(&s.guard);
    if let Some(left) = g.2.and_then(|t| t.checked_duration_since(Instant::now())) {
        return Err(left.as_secs() + 1);
    }
    if pin == s.pin {
        *g = (0, 0, None);
        return Ok(true);
    }
    g.0 += 1;
    if g.0 >= TRIES {
        let wait = 30u64 << g.1.min(6);
        *g = (0, g.1 + 1, Some(Instant::now() + Duration::from_secs(wait)));
    }
    Ok(false)
}

fn enter(w: &mut TcpStream, s: &Shared, who: IpAddr, pin: &str) -> io::Result<()> {
    match try_pin(s, pin) {
        Ok(true) => {
            s.say(format!("{who} {}", tr("masuk", "signed in")));
            let cookie =
                format!("Location: /\r\nSet-Cookie: rshare={}; HttpOnly; SameSite=Strict; Path=/\r\n", s.token);
            respond(w, "303 See Other", &cookie, "")
        }
        Ok(false) => respond(w, "403 Forbidden", "", &login(tr("PIN salah.", "Wrong PIN."))),
        Err(secs) => {
            let note = format!(
                "{} {secs} {}",
                tr("Terlalu banyak percobaan. Tunggu", "Too many tries. Wait"),
                tr("detik.", "seconds.")
            );
            respond(w, "429 Too Many Requests", "", &login(&note))
        }
    }
}

fn serve(stream: TcpStream, peer: SocketAddr, s: &Shared) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(60)))?;
    stream.set_write_timeout(Some(Duration::from_secs(60)))?;
    let mut w = stream.try_clone()?;
    let mut r = BufReader::new(stream);
    let Some(q) = read_request(&mut r) else { return Ok(()) };
    let who = peer.ip();
    let authed =
        q.header("cookie").is_some_and(|c| c.split(';').any(|p| p.trim().strip_prefix("rshare=") == Some(&s.token)));
    let pin_of = |text: &str| text.split('&').find_map(|p| p.strip_prefix("pin=")).map(str::to_string);
    if q.method == "POST" && q.path == "/masuk" {
        let mut body = String::new();
        r.take(q.length().unwrap_or(0).min(100)).read_to_string(&mut body)?;
        return enter(&mut w, s, who, &pin_of(&body).unwrap_or_default());
    }
    if !authed {
        return match (q.method.as_str(), pin_of(&q.query)) {
            // The address in the QR code carries the PIN.
            ("GET", Some(pin)) if q.path == "/" => enter(&mut w, s, who, &pin),
            ("GET", _) if q.path == "/" => respond(&mut w, "200 OK", "", &login("")),
            _ => respond(&mut w, "403 Forbidden", "", &login("")),
        };
    }
    let root = s.root();
    let missing = |w: &mut TcpStream| respond(w, "404 Not Found", "", &page(tr("Tidak ditemukan.", "Not found.")));
    match q.method.as_str() {
        "GET" if q.path == "/" => {
            let rel = q.query.split('&').find_map(|p| p.strip_prefix("d=")).and_then(decode).unwrap_or_default();
            match listing(&root, rel.trim_matches('/')) {
                Some(body) => respond(&mut w, "200 OK", "", &body),
                None => missing(&mut w),
            }
        }
        "GET" => match q.path.strip_prefix("/f/").and_then(decode).and_then(|p| inside(&root, &p)) {
            Some(path) if path.is_file() => download(&mut w, s, who, &q, &path),
            _ => missing(&mut w),
        },
        "PUT" => match q.path.strip_prefix("/u/").and_then(decode) {
            Some(target) => upload(&mut r, &mut w, s, who, &q, &root, &target),
            None => missing(&mut w),
        },
        _ => respond(&mut w, "405 Method Not Allowed", "", ""),
    }
}

/// The wanted part of a file of `len` bytes: the whole, or what a resumed download asks for.
fn range(header: Option<&str>, len: u64) -> Option<(u64, u64)> {
    let (from, to) = header?.strip_prefix("bytes=")?.split_once('-')?;
    let from: u64 = from.parse().ok()?;
    let to = if to.is_empty() { len.checked_sub(1)? } else { to.parse::<u64>().ok()?.min(len.checked_sub(1)?) };
    (from <= to).then_some((from, to))
}

fn download(w: &mut TcpStream, s: &Shared, who: IpAddr, q: &Request, path: &Path) -> io::Result<()> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("berkas");
    let part = range(q.header("range"), len);
    let (from, count, status, extra) = match part {
        Some((a, b)) => (a, b - a + 1, "206 Partial Content", format!("Content-Range: bytes {a}-{b}/{len}\r\n")),
        None => (0, len, "200 OK", String::new()),
    };
    write!(
        w,
        "HTTP/1.1 {status}\r\nContent-Type: application/octet-stream\r\nContent-Length: {count}\r\n\
         Content-Disposition: attachment; filename*=UTF-8''{}\r\nAccept-Ranges: bytes\r\n\
         X-Content-Type-Options: nosniff\r\nConnection: close\r\n{extra}\r\n",
        encode(name).replace('/', "%2F")
    )?;
    s.say(format!("{who} {} {name}", tr("mengunduh", "is downloading")));
    file.seek(SeekFrom::Start(from))?;
    io::copy(&mut file.take(count), w)?;
    Ok(())
}

fn upload(
    r: &mut impl Read,
    w: &mut TcpStream,
    s: &Shared,
    who: IpAddr,
    q: &Request,
    root: &Path,
    target: &str,
) -> io::Result<()> {
    let (folder, name) = target.rsplit_once('/').unwrap_or(("", target));
    let Some(dir) = inside(root, folder).filter(|d| d.is_dir() && name_ok(name)) else {
        return respond(w, "400 Bad Request", "", tr("nama tidak bisa dipakai", "this name cannot be used"));
    };
    let Some(len) = q.length() else { return respond(w, "411 Length Required", "", "") };
    if free_space(&dir).is_some_and(|free| free < len.saturating_add(SPARE)) {
        return respond(w, "507 Insufficient Storage", "", tr("ruang di Pi tidak cukup", "not enough room on the Pi"));
    }
    // Written under a hidden name and renamed when complete, so half a file never looks whole.
    let tag = random(6)?.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let part = dir.join(format!(".rshare-{tag}.part"));
    s.say(format!("{who} {} {name}", tr("mengirim", "is sending")));
    let done = (|| {
        let mut file = File::options().write(true).create_new(true).open(&part)?;
        if io::copy(&mut r.take(len), &mut file)? != len {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        file.sync_all()?;
        let to = free_name(&dir, name);
        fs::rename(&part, &to)?;
        Ok(to)
    })();
    match done {
        Ok(to) => {
            let saved = to.file_name().and_then(|n| n.to_str()).unwrap_or(name);
            s.say(format!("{} {saved} {} {who}", tr("Diterima", "Received"), tr("dari", "from")));
            respond(w, "201 Created", "", "")
        }
        Err(e) => {
            let _ = fs::remove_file(&part);
            s.say(format!("{} {name}", tr("Gagal menerima", "Failed to receive")));
            respond(w, "500 Internal Server Error", "", &escape(&e.to_string()))
        }
    }
}

#[cfg(test)]
mod tests;
