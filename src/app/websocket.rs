//! WebSocket tabs: connect / disconnect, the message composer and the message log.

use eframe::egui::{self, Align2, Color32, Id, RichText, Sense, Stroke, Ui, pos2, vec2};

use super::*;
use crate::icons;
use crate::pm::{self, paint_text};
use crate::theme::{Palette, icon_font, mono, pal, regular, semibold, MONO_SIZE};
use crate::ws::{WsCmd, WsData, WsEvent};

/// Messages kept per connection; older ones are dropped.
const MAX_MESSAGES: usize = 2000;

#[derive(Default)]
pub(super) enum WsStatus {
    #[default]
    Idle,
    Connecting,
    Connected,
    Closed(String),
    Error(String),
}

pub(super) struct WsMessage {
    pub outgoing: bool,
    pub time: chrono::DateTime<chrono::Local>,
    pub data: WsData,
}

/// A tab's WebSocket connection and its message log.
#[derive(Default)]
pub(super) struct WsSession {
    pub status: WsStatus,
    pub tx: Option<tokio::sync::mpsc::UnboundedSender<WsCmd>>,
    pub handle: Option<tokio::task::JoinHandle<()>>,
    pub messages: Vec<WsMessage>,
    /// The URL connected to and the handshake answer's headers.
    pub handshake: Option<(String, Vec<(String, String)>)>,
    pub connected_at: Option<Instant>,
    /// The request as it was when connecting, for History.
    pub snapshot: Option<Box<Request>>,
    pub filter: String,
    /// Message expanded in the log.
    pub open: Option<usize>,
    pub show_headers: bool,
}

impl WsSession {
    pub fn is_live(&self) -> bool {
        matches!(self.status, WsStatus::Connecting | WsStatus::Connected)
    }

    /// Stops the connection task (closing a tab, quitting).
    pub fn abort(&mut self) {
        if let Some(h) = self.handle.take() {
            h.abort();
        }
        self.tx = None;
    }
}

/// Label, font and color of a request's badge: the method, or `WS`.
pub(super) fn request_badge(p: &Palette, r: &Request, size: f32) -> (String, egui::FontId, Color32) {
    if r.is_websocket() {
        ("WS".into(), semibold(size), p.orange)
    } else {
        let (s, f) = pm::method_label_font(r.method, size);
        (s, f, p.method(r.method))
    }
}

impl RustmanApp {
    pub(super) fn ws_connect(&mut self, i: usize, ctx: &egui::Context) {
        let Some(tab) = self.tabs.get(i) else { return };
        if tab.ws.is_live() {
            return;
        }
        let vars = self.vars_for(tab.collection);
        let inherited = self.inherited_auth(tab.collection, tab.request.id);
        // The handshake is a GET without a body.
        let mut handshake = tab.request.clone();
        handshake.body.mode = BodyMode::None;
        handshake.method = Method::Get;
        let prepared = match http::prepare(&handshake, &vars, inherited.as_ref().map(|(a, _)| a)) {
            Ok(p) => p,
            Err(e) => {
                self.tabs[i].ws.status = WsStatus::Error(e);
                return;
            }
        };
        let tab_id = tab.request.id;
        let snapshot = Box::new(tab.request.clone());
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let net = http::network().as_ref().clone();
        let handle = self.runtime.spawn(crate::ws::run(prepared, net, cmd_rx, move |event| {
            let _ = tx.send(Msg::Ws { tab: tab_id, event });
            ctx.request_repaint();
        }));
        let ws = &mut self.tabs[i].ws;
        ws.abort();
        ws.status = WsStatus::Connecting;
        ws.tx = Some(cmd_tx);
        ws.handle = Some(handle);
        ws.handshake = None;
        ws.snapshot = Some(snapshot);
        ws.open = None;
    }

    pub(super) fn ws_disconnect(&mut self, i: usize) {
        let Some(tab) = self.tabs.get_mut(i) else { return };
        match tab.ws.status {
            WsStatus::Connected => {
                if let Some(tx) = &tab.ws.tx {
                    let _ = tx.send(WsCmd::Close);
                }
            }
            WsStatus::Connecting => {
                tab.ws.abort();
                tab.ws.status = WsStatus::Closed("Connection cancelled".into());
            }
            _ => {}
        }
    }

    /// Sends the composer's message, with `{{variables}}` filled in.
    pub(super) fn ws_send(&mut self, i: usize) {
        let Some(tab) = self.tabs.get(i) else { return };
        let vars = self.vars_for(tab.collection);
        let text = crate::vars::substitute(&tab.request.body.raw, &vars);
        if let (WsStatus::Connected, Some(tx)) = (&tab.ws.status, &tab.ws.tx) {
            let _ = tx.send(WsCmd::Send(WsData::Text(text)));
        }
    }

    pub(super) fn ws_event(&mut self, tab: Uuid, event: WsEvent) {
        let Some(t) = self.tabs.iter_mut().find(|t| t.request.id == tab) else { return };
        let ws = &mut t.ws;
        let mut log: Option<(script::LogLevel, String)> = None;
        let mut history: Option<Option<u16>> = None;
        match event {
            WsEvent::Connected { url, status, headers } => {
                log = Some((script::LogLevel::Info, format!("WebSocket connected to {url}")));
                ws.status = WsStatus::Connected;
                ws.connected_at = Some(Instant::now());
                ws.handshake = Some((url, headers));
                history = Some(Some(status));
            }
            WsEvent::Sent(data) => ws.messages.push(WsMessage { outgoing: true, time: chrono::Local::now(), data }),
            WsEvent::Received(data) => ws.messages.push(WsMessage { outgoing: false, time: chrono::Local::now(), data }),
            WsEvent::Closed { code, reason, by_server } => {
                let who = if by_server { "Disconnected by the server" } else { "Disconnected" };
                let detail = match (code, reason.trim()) {
                    (Some(c), "") => format!(" ({c})"),
                    (Some(c), r) => format!(" ({c} {r})"),
                    (None, "") => String::new(),
                    (None, r) => format!(" ({r})"),
                };
                let text = format!("{who}{detail}");
                log = Some((script::LogLevel::Info, format!("WebSocket: {text}")));
                ws.status = WsStatus::Closed(text);
                ws.tx = None;
                ws.handle = None;
            }
            WsEvent::Error(e) => {
                log = Some((script::LogLevel::Error, format!("WebSocket: {e}")));
                if matches!(ws.status, WsStatus::Connecting) {
                    history = Some(None);
                }
                ws.status = WsStatus::Error(e);
                ws.tx = None;
                ws.handle = None;
            }
        }
        if ws.messages.len() > MAX_MESSAGES {
            let extra = ws.messages.len() - MAX_MESSAGES;
            ws.messages.drain(..extra);
            ws.open = ws.open.and_then(|o| o.checked_sub(extra));
        }
        if let (Some(status), Some(snapshot)) = (history, ws.snapshot.take()) {
            self.ws.push_history(HistoryEntry { id: Uuid::new_v4(), timestamp: chrono::Local::now(), request: *snapshot, status, duration_ms: None });
        }
        if let Some((level, text)) = log {
            self.console.log(level, text);
        }
    }

}

/// The Message section of a WebSocket request: the composer and its Send button. Returns true
/// when Send was clicked.
pub(super) fn ws_composer(ui: &mut Ui, tab: &mut Tab, vars: &VarMap) -> bool {
    let p = pal(ui);
    let connected = matches!(tab.ws.status, WsStatus::Connected);
    let mut send = false;
    let base = Id::unique(("ws_msg", tab.request.id));
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (lang, label) in [(RawLang::Text, "Text"), (RawLang::Json, "JSON")] {
            if pm::pill_tab(ui, None, label, None, false, tab.request.body.raw_lang == lang).clicked() {
                tab.request.body.raw_lang = lang;
            }
        }
        if tab.request.body.raw_lang == RawLang::Json && pm::text_button(ui, None, "Beautify", false).clicked() {
            tab.request.body.raw = super::request::beautify(&tab.request.body.raw);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let resp = ui.add_enabled_ui(connected, |ui| pm::primary_button(ui, "Send")).inner;
            let tip = if connected { "Send the message (Ctrl+Enter)" } else { "Connect first" };
            if resp.on_hover_text(tip).on_disabled_hover_text(tip).clicked() {
                send = true;
            }
        });
    });
    ui.add_space(6.0);
    let json = tab.request.body.raw_lang == RawLang::Json;
    super::request::code_editor(ui, base, &mut tab.request.body.raw, json, vars);
    if json && !tab.request.body.raw.trim().is_empty() && !tab.request.body.raw.contains("{{")
        && let Err(e) = serde_json::from_str::<serde_json::Value>(&tab.request.body.raw)
    {
        ui.label(RichText::new(format!("{}  {e}", icons::WARNING)).color(p.orange).font(regular(12.0)));
    }
    send
}

impl RustmanApp {
    /// The lower pane of a WebSocket tab: connection status and the message log.
    pub(super) fn ws_panel(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let i = self.active;
        let tab = &mut self.tabs[i];
        let ws = &mut tab.ws;
        let base = Id::unique(("ws_log", tab.request.id));
        ui.add_space(6.0);
        let mut clear = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if pm::pill_tab(ui, None, "Messages", Some(ws.messages.len()), false, !ws.show_headers).clicked() {
                ws.show_headers = false;
            }
            let n_headers = ws.handshake.as_ref().map(|(_, h)| h.len());
            if pm::pill_tab(ui, None, "Handshake", n_headers, false, ws.show_headers).clicked() {
                ws.show_headers = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (dot, text) = match &ws.status {
                    WsStatus::Idle => (p.text3, "Not connected".to_string()),
                    WsStatus::Connecting => (p.orange, "Connecting…".to_string()),
                    WsStatus::Connected => {
                        let secs = ws.connected_at.map(|t| t.elapsed().as_secs()).unwrap_or(0);
                        (p.green_dot, format!("Connected  {:02}:{:02}", secs / 60, secs % 60))
                    }
                    WsStatus::Closed(why) => (p.text3, why.clone()),
                    WsStatus::Error(_) => (p.danger, "Error".to_string()),
                };
                if !ws.messages.is_empty() && pm::text_button(ui, Some(icons::TRASH), "Clear", false).clicked() {
                    clear = true;
                }
                if !ws.show_headers {
                    // In its own child: the text field inside would move a right-to-left cursor.
                    ui.allocate_ui(vec2(200.0, 28.0), |ui| pm::search_box(ui, base.with("filter"), &mut ws.filter, "Search messages", 200.0, 28.0));
                    ui.add_space(6.0);
                }
                ui.label(RichText::new(text).color(p.text2).font(regular(13.0)));
                let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 4.0, dot);
            });
        });
        if matches!(ws.status, WsStatus::Connected) {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
        if clear {
            ws.messages.clear();
            ws.open = None;
        }
        ui.add_space(6.0);

        if let WsStatus::Error(e) = &ws.status {
            egui::Frame::new().fill(p.danger.gamma_multiply(0.12)).corner_radius(4.0).inner_margin(8.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(e.as_str()).font(mono(12.5)).color(p.text)).wrap().selectable(true));
            });
            ui.add_space(6.0);
        }

        if ws.show_headers {
            match &ws.handshake {
                Some((url, headers)) => {
                    ui.label(RichText::new(format!("101 Switching Protocols  ·  {url}")).color(p.text2).font(regular(13.0)));
                    ui.add_space(6.0);
                    let rows: Vec<Vec<String>> = headers.iter().map(|(k, v)| vec![k.clone(), v.clone()]).collect();
                    egui::ScrollArea::vertical().id_salt(base.with("hs")).auto_shrink(false).show(ui, |ui| {
                        pm::ro_table(ui, &["Key", "Value"], &rows, &[0.35, 0.65], false);
                    });
                }
                None => {
                    ui.add_space(20.0);
                    ui.vertical_centered(|ui| ui.label(RichText::new("Connect to see the server's handshake headers").color(p.text2)));
                }
            }
            return;
        }

        if ws.messages.is_empty() {
            let avail = ui.available_rect_before_wrap();
            let mut center = ui.new_child(egui::UiBuilder::new().max_rect(avail).layout(egui::Layout::top_down(egui::Align::Center)));
            center.add_space((avail.height() * 0.25).max(10.0));
            pm::icon(&mut center, icons::PLUGS, 40.0, p.text3);
            center.add_space(10.0);
            let hint = match ws.status {
                WsStatus::Connected => "Connected. Messages you send and receive show up here",
                WsStatus::Connecting => "Connecting…",
                _ => "Enter a ws:// or wss:// URL and click Connect",
            };
            center.label(RichText::new(hint).color(p.text2));
            return;
        }

        let filter = ws.filter.trim().to_lowercase();
        let shown: Vec<usize> = (0..ws.messages.len())
            .rev()
            .filter(|&k| filter.is_empty() || ws.messages[k].data.display().to_lowercase().contains(&filter))
            .collect();
        let mut toggle = None;
        egui::ScrollArea::vertical().id_salt(base.with("scroll")).auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for k in shown {
                let m = &ws.messages[k];
                let open = ws.open == Some(k);
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
                if resp.hovered() || open {
                    ui.painter().rect_filled(rect, 4.0, p.row_hover);
                }
                ui.painter().hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, p.border));
                let (glyph, color) = if m.outgoing { (icons::UPLOAD_SIMPLE, p.orange) } else { (icons::DOWNLOAD_SIMPLE, p.green_dot) };
                let cy = rect.center().y;
                ui.painter().text(pos2(rect.left() + 14.0, cy), Align2::CENTER_CENTER, glyph, icon_font(14.0), color);
                let right = format!("{}  ·  {}", crate::http::human_size(m.data.len()), m.time.format("%H:%M:%S%.3f"));
                let right_w = pm::text_width(ui, &right, regular(12.0));
                ui.painter().text(pos2(rect.right() - 10.0, cy), Align2::RIGHT_CENTER, &right, regular(12.0), p.text3);
                let preview: String = m.data.display().chars().take(400).map(|c| if c == '\n' || c == '\r' { ' ' } else { c }).collect();
                let preview = if matches!(m.data, WsData::Binary(_)) { format!("[binary] {preview}") } else { preview };
                paint_text(ui, pos2(rect.left() + 32.0, cy), &preview, mono(MONO_SIZE - 0.5), p.text, rect.width() - right_w - 60.0);
                if resp.clicked() {
                    toggle = Some(k);
                }
                if open {
                    let text = match &m.data {
                        WsData::Text(t) => serde_json::from_str::<serde_json::Value>(t).map(|v| super::pretty_json(&v)).unwrap_or_else(|_| t.clone()),
                        WsData::Binary(_) => m.data.display(),
                    };
                    egui::Frame::new().inner_margin(egui::Margin { left: 32, right: 10, top: 6, bottom: 8 }).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            if pm::text_button(ui, Some(icons::COPY), "Copy", false).clicked() {
                                ui.ctx().copy_text(text.clone());
                            }
                        });
                        ui.add(egui::Label::new(RichText::new(&text).font(mono(MONO_SIZE)).color(p.text)).wrap().selectable(true));
                    });
                    ui.painter().hline(ui.min_rect().x_range(), ui.min_rect().bottom(), Stroke::new(1.0, p.border));
                }
            }
        });
        if let Some(k) = toggle {
            ws.open = if ws.open == Some(k) { None } else { Some(k) };
        }
    }
}
