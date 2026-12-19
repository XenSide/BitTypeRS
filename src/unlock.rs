//! Master password prompt, in a child process like the picker (`bittypers --unlock`).
//! A console prompt fails when Windows hands new consoles to Windows Terminal: the window
//! never shows and the CLI reads end-of-file. The password goes back to the parent over
//! a pipe, and from there to `bw unlock --passwordenv` in that one child's environment.
use crate::picker::{
    FOOTER, HAIRLINE, HEADER, INK, MUTED, DIM, SECTION, WIDTH, backdrop, chip, chip_width, ink, popup, text,
};
use eframe::egui::{self, Color32 as Color, FontId, Key, RichText, Sense, Stroke, ViewportCommand, pos2, vec2, Rect};
use serde::{Deserialize, Serialize};
use std::{
    io::{BufRead, BufReader, Write},
    os::windows::process::CommandExt,
    process::{Command, Stdio},
};
use windows_sys::Win32::{
    Foundation::HWND,
    System::Threading::CREATE_NO_WINDOW,
    UI::WindowsAndMessaging::{AllowSetForegroundWindow, GetForegroundWindow},
};
use zeroize::{Zeroize, Zeroizing};

const WARN: Color = Color::from_rgb(240, 160, 120);

#[derive(Serialize, Deserialize)]
struct Ask {
    email: String,
    server: String,
    problem: String,
    window: usize,
}

/// Shows the prompt and returns the password, or None when the user cancels.
pub fn ask(email: &str, server: &str, problem: &str) -> Result<Option<Zeroizing<String>>, String> {
    let mut child = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
        .arg("--unlock")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Could not open the unlock prompt: {e}"))?;
    unsafe { AllowSetForegroundWindow(child.id()) };
    let ask = Ask {
        email: email.into(),
        server: server.into(),
        problem: problem.into(),
        window: unsafe { GetForegroundWindow() } as usize,
    };
    let mut line = serde_json::to_vec(&ask).map_err(|e| e.to_string())?;
    line.push(b'\n');
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(&line).map_err(|_| "The unlock prompt closed.")?;
    drop(stdin);
    let mut password = Zeroizing::new(String::new());
    let _ = BufReader::new(child.stdout.take().unwrap()).read_line(&mut password);
    let status = child.wait();
    crate::log::line(&format!("unlock prompt closed: {status:?}, password entered: {}", !password.trim().is_empty()));
    let len = password.trim_end_matches(['\r', '\n']).len();
    password.truncate(len);
    Ok((!password.is_empty()).then_some(password))
}

struct Prompt {
    ask: Ask,
    password: String,
    glass: bool,
}
impl Drop for Prompt {
    fn drop(&mut self) {
        self.password.zeroize();
    }
}

impl eframe::App for Prompt {
    fn raw_input_hook(&mut self, _: &egui::Context, raw: &mut egui::RawInput) {
        crate::win::typed_text(raw)
    }

    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.; 4]
    }
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let escape = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
        let mut submit = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter));
        let mut cancel = escape;
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
            let area = ui.max_rect();
            let p = ui.painter().clone();
            backdrop(&p, area, self.glass);
            if ui.interact(area, ui.id().with("drag"), Sense::drag()).drag_started() {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag)
            }
            // Padlock where the picker has its magnifier.
            let c = area.left_top() + vec2(24., 31.);
            let stroke = Stroke::new(1.7, MUTED);
            p.rect_stroke(Rect::from_center_size(c + vec2(0., 2.), vec2(13., 10.)), 2., stroke, egui::StrokeKind::Middle);
            let arc: Vec<_> = (0..=12)
                .map(|i| {
                    let a = std::f32::consts::PI * (1. + i as f32 / 12.);
                    c + vec2(4.2 * a.cos(), -3. + 4.2 * a.sin())
                })
                .collect();
            p.add(egui::Shape::line(arc, stroke));
            let input = Rect::from_min_size(area.left_top() + vec2(44., 15.), vec2(area.width() - 64., 30.));
            let edit = ui.put(
                input,
                egui::TextEdit::singleline(&mut self.password)
                    .password(true)
                    .frame(false)
                    .vertical_align(egui::Align::Center)
                    .margin(0)
                    .text_color(INK)
                    .font(FontId::proportional(18.))
                    .hint_text(RichText::new("Master password").color(DIM).size(18.)),
            );
            edit.request_focus();
            p.hline(area.x_range(), area.top() + HEADER, Stroke::new(1., HAIRLINE));
            let band = Rect::from_min_size(area.min + vec2(20., HEADER + 4.), vec2(area.width() - 40., SECTION - 4.));
            if self.ask.problem.is_empty() {
                text(&p, band, &format!("Unlock BitTypeRS for {}", self.ask.email), 12., DIM);
            } else {
                text(&p, band, &self.ask.problem, 12., WARN);
            }
            let footer = Rect::from_min_max(pos2(area.left() + 16., area.bottom() - FOOTER), pos2(area.right() - 10., area.bottom()));
            p.hline(area.x_range(), footer.top(), Stroke::new(1., HAIRLINE));
            let mut right = footer.right() - 6.;
            let mut placed = vec![];
            for (label, key) in [("Unlock", "Enter"), ("Cancel", "Esc")] {
                let (w, k) = (ink(&p, label, 12.5, MUTED).0.size().x, chip_width(&p, key));
                let rect = Rect::from_min_max(pos2(right - w - k - 22., footer.center().y - 14.), pos2(right, footer.center().y + 14.));
                right = rect.left();
                placed.push((rect, label, w, key, k));
            }
            let pill = Rect::from_min_max(pos2(right - 4., footer.center().y - 17.), pos2(footer.right(), footer.center().y + 17.));
            p.rect_filled(pill, 9., Color::from_white_alpha(8));
            p.rect_stroke(pill, 9., Stroke::new(1., Color::from_white_alpha(20)), egui::StrokeKind::Inside);
            for (n, (rect, label, w, key, k)) in placed.into_iter().enumerate() {
                let button = ui.interact(rect, ui.id().with(label), Sense::click());
                if button.hovered() {
                    p.rect_filled(rect, 6., Color::from_white_alpha(12));
                }
                if n > 0 {
                    p.vline(rect.right(), rect.y_range().shrink(6.), Stroke::new(1., HAIRLINE));
                }
                let tone = if n == 0 { INK } else { MUTED };
                text(&p, Rect::from_min_size(rect.min + vec2(9., 0.), vec2(w, rect.height())), label, 12.5, tone);
                chip(&p, Rect::from_center_size(pos2(rect.right() - 8. - k / 2., rect.center().y), vec2(k, 19.)), key);
                if button.clicked() {
                    if n == 0 { submit = true } else { cancel = true }
                }
            }
            let place = Rect::from_min_max(footer.min, pos2(pill.left() - 10., footer.bottom()));
            text(&p, place, &self.ask.server, 12.5, DIM);
        });
        if submit && !self.password.is_empty() {
            let mut out = std::io::stdout();
            let _ = out.write_all(self.password.as_bytes()).and_then(|_| out.write_all(b"\n")).and_then(|_| out.flush());
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else if cancel {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
}

/// Child process entry point: `bittypers --unlock`.
pub fn child() -> Result<(), String> {
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).map_err(|e| e.to_string())?;
    let ask: Ask = serde_json::from_str(&line).map_err(|_| "Expected the unlock request on stdin")?;
    let near = ask.window as HWND;
    let height = HEADER + SECTION + FOOTER;
    popup([WIDTH, height], near, height, |_, _, glass| Prompt { ask, password: String::new(), glass })
}
