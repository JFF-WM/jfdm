//! jfdm: a minimal greetd greeter. PAM, VTs and privileges are all greetd's job.

use adw::prelude::*;
use greetd_ipc::{codec::SyncCodec, AuthMessageType, Request, Response};
use gtk::{gdk, gio, glib};
use std::{
    cell::Cell, collections::HashSet, env, fs, os::unix::net::UnixStream, path::Path,
    process::Command, rc::Rc, time::Duration,
};

/// Installed Wayland sessions are read from here, the first directory wins on a name clash.
const SESSION_DIRS: &[&str] = &[
    "/usr/local/share/wayland-sessions",
    "/usr/share/wayland-sessions",
];

#[derive(Clone)]
struct Session {
    id: String,
    name: String,
    exec: String,
    desktops: String,
}

fn parse_session(id: &str, text: &str) -> Option<Session> {
    let (mut name, mut exec, mut desktops) = (None, None, None);
    let mut in_entry = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        let Some((key, value)) = line.split_once('=').filter(|_| in_entry) else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "Name" => name = Some(value.to_string()),
            "Exec" => exec = Some(value.to_string()),
            "DesktopNames" => desktops = Some(value.trim_end_matches(';').replace(';', ":")),
            "Hidden" | "NoDisplay" if value == "true" => return None,
            _ => {}
        }
    }
    Some(Session {
        id: id.into(),
        name: name?,
        exec: exec?,
        desktops: desktops.unwrap_or_else(|| id.into()),
    })
}

/// `jff` comes first and is always offered, then everything else by name.
fn sessions() -> Vec<Session> {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for entry in SESSION_DIRS
        .iter()
        .filter_map(|d| fs::read_dir(d).ok())
        .flatten()
        .flatten()
    {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "desktop") {
            continue;
        }
        let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        // Seen before parsing, so a hidden local file also hides the system one.
        if seen.insert(id.to_string()) {
            found.extend(
                fs::read_to_string(&path)
                    .ok()
                    .and_then(|t| parse_session(id, &t)),
            );
        }
    }
    if !found.iter().any(|s| s.id == "jff") {
        found.extend(parse_session("jff", "[Desktop Entry]\nName=jff\nExec=jff"));
    }
    found.sort_by_key(|s| (s.id != "jff", s.name.to_lowercase()));
    found
}

/// Where the last successful username is kept. `JFDM_USER_FILE` overrides it.
const USER_FILE: &str = "/var/cache/jfdm/last-user";

const CSS: &str = "
window { background: #14171f; color: #e6e8ee; }
.clock { font-size: 72px; font-weight: 200; }
.date { color: #8b91a3; margin-bottom: 32px; }
entry, dropdown > button, .login { min-height: 40px; border-radius: 10px; }
.error { color: #ff7b85; }
.power { color: #8b91a3; }
";

fn main() -> glib::ExitCode {
    let mut dry_run = false;
    for arg in env::args().skip(1) {
        match arg.as_str() {
            "--dry-run" => dry_run = true,
            _ => {
                eprintln!("usage: jfdm [--dry-run]");
                return glib::ExitCode::FAILURE;
            }
        }
    }
    if !dry_run && env::var_os("GREETD_SOCK").is_none() {
        eprintln!("jfdm: GREETD_SOCK is not set (use --dry-run to test the UI)");
        return glib::ExitCode::FAILURE;
    }

    // NON_UNIQUE: the greeter must not depend on a session D-Bus.
    let app = adw::Application::builder()
        .application_id("dev.jff.jfdm")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_startup(|_| {
        adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
        let css = gtk::CssProvider::new();
        css.load_from_data(CSS);
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &css,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
    });
    app.connect_activate(move |app| build_ui(app, dry_run));
    app.run_with_args::<&str>(&[])
}

/// "br abnt2" for the active layout in the reply of `jff msg keyboard-layouts`.
fn layout_label(json: &str) -> Option<String> {
    let active = json.split_once("\"active\":")?.1.split(',').next()?;
    let entry = json
        .split("{\"index\":")
        .skip(1)
        .find(|e| e.split(',').next() == Some(active))?;
    let field = |key: &str| {
        let (_, rest) = entry.split_once(&format!("\"{key}\":\""))?;
        rest.split('"').next()
    };
    let name = field("code").or_else(|| field("name"))?;
    Some(match field("variant") {
        Some(variant) => format!("{name} {variant}"),
        None => name.to_string(),
    })
}

/// Ask jff for the layout, or with `next` switch first. The button stays hidden without jff.
fn refresh_layout(button: &gtk::Button, next: bool) {
    let button = button.clone();
    glib::spawn_future_local(async move {
        let label = gio::spawn_blocking(move || {
            let args: &[&str] = if next {
                &["msg", "switch-layout", "next"]
            } else {
                &["msg", "keyboard-layouts"]
            };
            let output = Command::new("jff").args(args).output().ok()?;
            layout_label(&String::from_utf8_lossy(&output.stdout))
        })
        .await
        .ok()
        .flatten();
        if let Some(label) = &label {
            button.set_label(label);
        }
        button.set_visible(label.is_some());
    });
}

/// People who can log in: regular UIDs with a real shell, from /etc/passwd.
fn users() -> Vec<String> {
    let passwd = fs::read_to_string("/etc/passwd").unwrap_or_default();
    passwd
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split(':').collect();
            let [name, _, uid, _, _, _, shell] = fields[..] else {
                return None;
            };
            let regular = (1000..=60000).contains(&uid.parse::<u32>().ok()?);
            let login = !shell.ends_with("/nologin") && !shell.ends_with("/false");
            (regular && login).then(|| name.to_string())
        })
        .collect()
}

fn build_ui(app: &adw::Application, dry_run: bool) {
    let user_file = env::var("JFDM_USER_FILE").unwrap_or_else(|_| USER_FILE.into());
    let remembered = fs::read_to_string(&user_file).unwrap_or_default();

    let clock = gtk::Label::builder()
        .css_classes(["clock", "numeric"])
        .build();
    let date = gtk::Label::builder().css_classes(["date"]).build();
    let tick = {
        let (clock, date) = (clock.clone(), date.clone());
        move || {
            if let Ok(now) = glib::DateTime::now_local() {
                clock.set_label(&now.format("%H:%M").unwrap_or_default());
                date.set_label(&now.format("%A, %-d %B").unwrap_or_default());
            }
            glib::ControlFlow::Continue
        }
    };
    tick();
    glib::timeout_add_seconds_local(1, tick);

    let username = gtk::Entry::builder()
        .placeholder_text("Username")
        .text(remembered.trim())
        .build();
    let password = gtk::Entry::builder()
        .placeholder_text("Password")
        .visibility(false)
        .input_purpose(gtk::InputPurpose::Password)
        .build();
    let sessions = sessions();
    let labels: Vec<&str> = sessions.iter().map(|s| s.name.as_str()).collect();
    let session = gtk::DropDown::from_strings(&labels);
    // Saved beside the username. An uninstalled or unknown session falls back to the first.
    let session_file = Path::new(&user_file).with_file_name("last-session");
    let last = fs::read_to_string(&session_file).unwrap_or_default();
    if let Some(index) = sessions.iter().position(|s| s.id == last.trim()) {
        session.set_selected(index as u32);
    }
    let button = gtk::Button::builder()
        .label("Log in")
        .css_classes(["login", "suggested-action"])
        .build();
    let error = gtk::Label::builder()
        .css_classes(["error"])
        .wrap(true)
        .max_width_chars(36)
        .build();

    let form = gtk::Box::new(gtk::Orientation::Vertical, 10);
    form.set_width_request(300);
    form.append(&username);
    // One user is filled in. Several get a dropdown that drives the hidden entry.
    let users = users();
    if users.len() == 1 && username.text().is_empty() {
        username.set_text(&users[0]);
    } else if users.len() > 1 {
        let names: Vec<&str> = users.iter().map(String::as_str).collect();
        let picker = gtk::DropDown::from_strings(&names);
        let index = users
            .iter()
            .position(|u| u.as_str() == username.text().as_str())
            .unwrap_or(0);
        picker.set_selected(index as u32);
        username.set_text(&users[index]);
        username.set_visible(false);
        let (username, password) = (username.clone(), password.clone());
        picker.connect_selected_notify(move |picker| {
            if let Some(user) = users.get(picker.selected() as usize) {
                username.set_text(user);
                password.set_text("");
            }
        });
        form.append(&picker);
    }
    form.append(&password);
    form.append(&session);
    form.append(&button);

    let column = gtk::Box::new(gtk::Orientation::Vertical, 6);
    column.set_halign(gtk::Align::Center);
    column.set_valign(gtk::Align::Center);
    column.append(&clock);
    column.append(&date);
    column.append(&form);
    column.append(&error);

    let power = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    power.set_halign(gtk::Align::End);
    power.set_valign(gtk::Align::End);
    power.set_margin_end(24);
    power.set_margin_bottom(24);
    for (icon, tip, verb) in [
        ("system-reboot-symbolic", "Reboot", "reboot"),
        ("system-shutdown-symbolic", "Power off", "poweroff"),
    ] {
        let b = gtk::Button::builder()
            .icon_name(icon)
            .tooltip_text(tip)
            .css_classes(["flat", "circular", "power"])
            .build();
        let error = error.clone();
        // The first click arms the button; a second one within 3 seconds confirms.
        let pending: Rc<Cell<Option<glib::SourceId>>> = Rc::default();
        let disarm = move |b: &gtk::Button| {
            b.set_icon_name(icon);
            b.set_css_classes(&["flat", "circular", "power"]);
        };
        b.connect_clicked(move |b| {
            let Some(timeout) = pending.take() else {
                b.set_label(&format!("{tip}?"));
                b.set_css_classes(&["destructive-action"]);
                let (button, pending_timeout) = (b.clone(), pending.clone());
                pending.set(Some(glib::timeout_add_seconds_local_once(3, move || {
                    pending_timeout.set(None);
                    disarm(&button);
                })));
                return;
            };
            timeout.remove();
            disarm(b);
            if dry_run {
                println!("dry-run: systemctl {verb}");
            } else {
                // Off the UI thread: systemctl can be slow to answer.
                let (error, b) = (error.clone(), b.clone());
                b.set_sensitive(false);
                glib::spawn_future_local(async move {
                    let ok = gio::spawn_blocking(move || {
                        Command::new("systemctl")
                            .arg(verb)
                            .status()
                            .is_ok_and(|s| s.success())
                    })
                    .await
                    .unwrap_or(false);
                    if !ok {
                        error.set_label(&format!("systemctl {verb} failed"));
                    }
                    b.set_sensitive(true);
                });
            }
        });
        power.append(&b);
    }

    let layout = gtk::Button::builder()
        .tooltip_text("Keyboard layout (click to switch)")
        .css_classes(["flat", "power"])
        .halign(gtk::Align::Start)
        .valign(gtk::Align::End)
        .margin_start(24)
        .margin_bottom(24)
        .visible(false)
        .build();
    layout.connect_clicked(|b| refresh_layout(b, true));
    refresh_layout(&layout, false);
    {
        // Layout hotkeys change it behind our back, so look again every second.
        let layout = layout.clone();
        glib::timeout_add_seconds_local(1, move || {
            refresh_layout(&layout, false);
            glib::ControlFlow::Continue
        });
    }

    let root = gtk::Overlay::new();
    root.set_child(Some(&column));
    root.add_overlay(&power);
    root.add_overlay(&layout);
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("jfdm")
        .content(&root)
        .fullscreened(true)
        .build();

    // Enter in the password field and the button both end up here.
    let busy = Rc::new(Cell::new(false));
    let submit: Rc<dyn Fn()> = {
        let (app, username, password) = (app.clone(), username.clone(), password.clone());
        let session = session.clone();
        Rc::new(move || {
            let user = username.text().trim().to_string();
            if user.is_empty() {
                username.grab_focus();
                return;
            }
            if busy.replace(true) {
                return;
            }
            let secret = password.text().to_string();
            let index = session.selected() as usize;
            let chosen = sessions.get(index).unwrap_or(&sessions[0]).clone();
            error.set_label("");
            form.set_sensitive(false);

            let (app, form, password) = (app.clone(), form.clone(), password.clone());
            let (error, busy, user_file) = (error.clone(), busy.clone(), user_file.clone());
            let (session_file, session_id) = (session_file.clone(), chosen.id.clone());
            glib::spawn_future_local(async move {
                let name = user.clone();
                // PAM can take seconds, so the IPC runs off the UI thread.
                let result = gio::spawn_blocking(move || {
                    if dry_run {
                        mock_login(&name, &secret, &chosen)
                    } else {
                        login(&name, secret, &chosen)
                    }
                })
                .await
                .unwrap_or_else(|_| Err("Login worker crashed".into()));

                match result {
                    Ok(()) => {
                        if !dry_run {
                            // Best effort: a read-only cache must not block the login.
                            let _ = fs::write(&user_file, &user);
                            let _ = fs::write(&session_file, &session_id);
                        }
                        app.quit();
                    }
                    Err(message) => {
                        error.set_label(&message);
                        password.set_text("");
                        form.set_sensitive(true);
                        password.grab_focus();
                        busy.set(false);
                    }
                }
            });
        })
    };
    {
        let submit = submit.clone();
        password.connect_activate(move |_| submit());
    }
    button.connect_clicked(move |_| submit());
    {
        let password = password.clone();
        username.connect_activate(move |_| {
            password.grab_focus();
        });
    }

    if dry_run {
        // Esc leaves the mock greeter. The real one has nowhere to go.
        let keys = gtk::EventControllerKey::new();
        let app = app.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                app.quit();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);
    }

    window.present();
    if username.text().is_empty() {
        username.grab_focus();
    } else {
        password.grab_focus();
    }
}

/// One whole login attempt on a fresh connection. On failure the half-made session is
/// cancelled, so the next attempt starts clean.
fn login(user: &str, password: String, session: &Session) -> Result<(), String> {
    let path = env::var_os("GREETD_SOCK").ok_or("GREETD_SOCK is not set")?;
    let mut sock = UnixStream::connect(path).map_err(|e| format!("greetd: {e}"))?;
    let result = converse(&mut sock, user, password, session);
    if result.is_err() {
        let _ = roundtrip(&mut sock, Request::CancelSession);
    }
    result
}

fn roundtrip(sock: &mut UnixStream, request: Request) -> Result<Response, String> {
    request.write_to(sock).map_err(|e| format!("greetd: {e}"))?;
    Response::read_from(sock).map_err(|e| format!("greetd: {e}"))
}

fn converse(
    sock: &mut UnixStream,
    user: &str,
    password: String,
    session: &Session,
) -> Result<(), String> {
    let mut password = Some(password);
    let mut notice = None; // what PAM said, e.g. "account locked"
    let mut response = roundtrip(
        sock,
        Request::CreateSession {
            username: user.into(),
        },
    )?;
    loop {
        match response {
            Response::Success => break,
            Response::Error { description, .. } => {
                return Err(notice.unwrap_or_else(|| format!("Login failed: {description}")));
            }
            Response::AuthMessage {
                auth_message_type,
                auth_message,
            } => {
                let answer = match auth_message_type {
                    // Only one password field: a second prompt (expired password, OTP)
                    // is reported instead of being fed the same secret again.
                    AuthMessageType::Secret => Some(
                        password
                            .take()
                            .ok_or_else(|| format!("Unsupported extra prompt: {auth_message}"))?,
                    ),
                    AuthMessageType::Visible => {
                        return Err(format!("Unsupported prompt: {auth_message}"));
                    }
                    AuthMessageType::Info | AuthMessageType::Error => {
                        notice = Some(auth_message);
                        None
                    }
                };
                response = roundtrip(sock, Request::PostAuthMessageResponse { response: answer })?;
            }
        }
    }

    let start = Request::StartSession {
        // greetd hands this to `sh`, so the Exec line goes through as it is.
        cmd: vec![session.exec.clone()],
        env: vec![
            "XDG_SESSION_TYPE=wayland".into(),
            format!("XDG_SESSION_DESKTOP={}", session.id),
            format!("XDG_CURRENT_DESKTOP={}", session.desktops),
        ],
    };
    match roundtrip(sock, start)? {
        Response::Success => Ok(()),
        Response::Error { description, .. } => {
            Err(format!("Could not start session: {description}"))
        }
        Response::AuthMessage { .. } => Err("Unexpected reply from greetd".into()),
    }
}

/// `--dry-run`: any username with the password `jff` succeeds.
fn mock_login(user: &str, password: &str, session: &Session) -> Result<(), String> {
    std::thread::sleep(Duration::from_millis(600));
    if password != "jff" {
        return Err("Login failed: wrong password (dry-run password is \"jff\")".into());
    }
    println!("dry-run: would start {:?} for {user}", session.exec);
    Ok(())
}
