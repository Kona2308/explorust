//! Window for sending files to another PC and receiving them.

use crate::lan::{self, Finder, Progress, Receiver, Wake};
use crate::lang::tr;
use crate::theme::{BAR_LINE, MUTED, TEXT};
use crate::{file_name, fsops, App};
use eframe::egui::{self, Color32, RichText};
use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::Duration;

#[derive(Default)]
pub(crate) struct Lan {
    pub(crate) open: bool,
    pub(crate) finder: Option<Finder>,
    pub(crate) receiver: Option<Receiver>,
    pub(crate) transfers: Vec<Arc<Progress>>,
    pub(crate) peer: Option<SocketAddr>,
    pub(crate) address: String,
    pub(crate) code: String,
    /// Folder for received files; Downloads when empty
    folder: Option<PathBuf>,
    own_name: String,
    own_address: String,
    own_addresses: HashSet<IpAddr>,
    note: Option<String>,
}

fn button(label: &str) -> egui::Button<'_> {
    egui::Button::new(label).min_size(egui::vec2(88.0, 26.0)).fill(Color32::from_rgb(62, 62, 62))
}

fn line(ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter().hline(r.x_range(), r.center().y, egui::Stroke::new(1.0_f32, BAR_LINE));
}

impl Lan {
    pub(crate) fn busy(&self) -> bool {
        self.transfers.iter().any(|t| t.running())
    }
}

impl App {
    fn wake(&self) -> Wake {
        let ctx = self.ctx.clone();
        Arc::new(move || ctx.request_repaint())
    }

    pub(crate) fn open_lan(&mut self) {
        self.lan.open = true;
        self.lan.own_name = lan::pc_name();
        self.lan.own_address = lan::own_address().map_or("–".into(), |a| a.to_string());
        self.lan.own_addresses = lan::own_addresses();
        // tests do not talk to the network
        if self.window != 0 && self.lan.finder.is_none() {
            self.lan.finder = Some(Finder::start(self.wake()));
        }
    }

    pub(crate) fn poll_lan(&mut self, ctx: &egui::Context) {
        let mut arrived = Vec::new();
        if let Some(r) = &self.lan.receiver {
            self.lan.transfers.extend(r.started.try_iter());
            arrived.extend(r.arrived.try_iter());
            if r.blocked.load(Relaxed) {
                self.lan.receiver = None;
                self.lan.note = Some(
                    tr(
                        "Receiving was turned off because the code was entered incorrectly too often.",
                        "Der Empfang wurde ausgeschaltet, weil der Code zu oft falsch eingegeben wurde.",
                    )
                    .into(),
                );
            }
        }
        for (dir, paths) in arrived {
            if self.current_dir() == Some(dir.as_path()) {
                self.reload();
                self.selected = paths.into_iter().collect();
                self.status_dirty = true;
            }
        }
        if self.lan.busy() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    pub(crate) fn start_receiving(&mut self, port: u16) {
        let folder = self.lan.folder.clone().or_else(dirs::download_dir).or_else(dirs::home_dir);
        let Some(folder) = folder else { return };
        self.lan.note = None;
        match Receiver::start(port, folder, self.wake()) {
            Ok(r) => self.lan.receiver = Some(r),
            Err(e) => self.lan.note = Some(e),
        }
    }

    /// The selected files, and where they would go
    fn lan_ready(&self) -> Option<(SocketAddr, Vec<PathBuf>)> {
        let to = if self.lan.address.trim().is_empty() { self.lan.peer? } else { lan::parse_peer(&self.lan.address)? };
        let code_ok = self.lan.code.len() == 6 && self.lan.code.bytes().all(|b| b.is_ascii_digit());
        if !code_ok || self.current_dir().is_none() || self.selected.is_empty() {
            return None;
        }
        let mut paths: Vec<PathBuf> = self.selected.iter().cloned().collect();
        paths.sort();
        Some((to, paths))
    }

    pub(crate) fn lan_send(&mut self) {
        if let Some((to, paths)) = self.lan_ready() {
            self.lan.transfers.retain(|t| t.running());
            let t = lan::send(to, self.lan.code.clone(), paths, self.wake());
            self.lan.transfers.push(t);
            self.lan.code.clear();
        }
    }

    pub(crate) fn lan_ui(&mut self, ctx: &egui::Context) {
        if !self.lan.open {
            return;
        }
        let mut open = true;
        egui::Window::new(RichText::new(tr("Wi-Fi transfer", "WLAN-Transfer")).size(14.0))
            .id(egui::Id::new("lan"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            // on the right, so that files can still be selected
            .default_pos(ctx.screen_rect().right_top() + egui::vec2(-440.0, 100.0))
            .show(ctx, |ui| {
                ui.set_width(400.0);
                self.lan_send_ui(ui);
                ui.add_space(6.0);
                line(ui);
                ui.add_space(6.0);
                self.lan_receive_ui(ui);
                self.lan_transfers_ui(ui);
            });
        if !open {
            // receiving stays on until it is turned off; the search is only needed here
            self.lan.open = false;
            self.lan.finder = None;
        }
    }

    fn lan_send_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new(tr("Send", "Senden")).strong().size(14.0));
        let files = match (self.current_dir().is_some(), self.selected.len()) {
            (true, 1) => file_name(self.selected.iter().next().unwrap()),
            (true, n) if n > 1 => format!("{} {}", fsops::fmt_items(n), tr("selected", "ausgewählt")),
            _ => tr("Select files or folders in the main window.", "Dateien oder Ordner im Hauptfenster auswählen.").into(),
        };
        ui.label(files);
        ui.add_space(6.0);

        let peers = self.lan.finder.as_ref().map(|f| f.peers.lock().unwrap().clone()).unwrap_or_default();
        let peers: Vec<_> = peers.into_iter().filter(|p| !self.lan.own_addresses.contains(&p.addr.ip())).collect();
        if self.lan.peer.map_or(true, |a| !peers.iter().any(|p| p.addr == a)) {
            self.lan.peer = if let [only] = peers.as_slice() { Some(only.addr) } else { None };
        }
        if peers.is_empty() {
            ui.label(
                RichText::new(tr(
                    "Searching for PCs… Open this window on the other PC and turn on receiving.",
                    "Suche nach PCs… Auf dem anderen PC dieses Fenster öffnen und den Empfang einschalten.",
                ))
                .color(MUTED),
            );
        }
        for p in &peers {
            let on = self.lan.peer == Some(p.addr) && self.lan.address.trim().is_empty();
            if ui.radio(on, format!("{}  ({})", p.name, p.addr.ip())).clicked() {
                self.lan.peer = Some(p.addr);
                self.lan.address.clear();
            }
        }
        ui.add_space(6.0);
        egui::Grid::new("lan_fields").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            let l = ui.label(tr("Code of the other PC", "Code des anderen PCs"));
            ui.add(egui::TextEdit::singleline(&mut self.lan.code).char_limit(6).desired_width(80.0)).labelled_by(l.id);
            ui.end_row();
            let l = ui.label(tr("IP address if not listed", "IP-Adresse, falls nicht gefunden"));
            ui.add(egui::TextEdit::singleline(&mut self.lan.address).char_limit(21).desired_width(150.0)).labelled_by(l.id);
            ui.end_row();
        });
        ui.add_space(6.0);
        let ready = self.lan_ready().is_some();
        if ui.add_enabled(ready, button(tr("Send files", "Dateien senden"))).clicked() {
            self.lan_send();
        }
    }

    fn lan_receive_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new(tr("Receive", "Empfangen")).strong().size(14.0));
        let here = self.current_dir().map(|d| d.to_path_buf());
        let folder = match &self.lan.receiver {
            Some(r) => Some(r.target.lock().unwrap().clone()),
            None => self.lan.folder.clone().or_else(dirs::download_dir),
        };
        if let Some(r) = &self.lan.receiver {
            let code = r.code.lock().unwrap().clone();
            ui.label(tr("Enter this code on the other PC:", "Diesen Code am anderen PC eingeben:"));
            ui.label(RichText::new(code).size(30.0).color(TEXT).monospace());
            ui.label(format!("{}  ·  {}", self.lan.own_name, self.lan.own_address));
        } else {
            ui.label(
                RichText::new(tr(
                    "Windows may ask about the firewall the first time. Private networks are enough.",
                    "Beim ersten Mal fragt Windows eventuell nach der Firewall. Private Netzwerke genügen.",
                ))
                .color(MUTED),
            );
        }
        if let Some(f) = &folder {
            ui.add(egui::Label::new(format!("{} {}", tr("Save in:", "Speichern in:"), f.display())).truncate());
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if self.lan.receiver.is_some() {
                if ui.add(button(tr("Turn off receiving", "Empfang ausschalten"))).clicked() {
                    self.lan.receiver = None;
                }
            } else if ui.add(button(tr("Turn on receiving", "Empfang einschalten"))).clicked() {
                self.start_receiving(lan::PORT);
            }
            let other = here.is_some() && here != folder;
            if ui.add_enabled(other, button(tr("Save in current folder", "Im aktuellen Ordner speichern"))).clicked() {
                if let (Some(r), Some(h)) = (&self.lan.receiver, &here) {
                    *r.target.lock().unwrap() = h.clone();
                }
                self.lan.folder = here;
            }
        });
        if let Some(n) = &self.lan.note {
            ui.label(RichText::new(n).color(Color32::from_rgb(255, 153, 164)));
        }
    }

    fn lan_transfers_ui(&mut self, ui: &mut egui::Ui) {
        let extra = self.lan.transfers.len().saturating_sub(4);
        let mut old = extra;
        // keep the list short, but never drop a running transfer
        self.lan.transfers.retain(|t| t.running() || old == 0 || { old -= 1; false });
        for t in &self.lan.transfers {
            ui.add_space(6.0);
            line(ui);
            ui.add_space(6.0);
            let peer = t.peer.lock().unwrap().clone();
            ui.label(match t.incoming {
                true => format!("{} {peer}", tr("From", "Von")),
                false => format!("{} {peer}", tr("To", "An")),
            });
            let result = t.result.lock().unwrap().clone();
            match result {
                Some(Ok(m)) => {
                    ui.label(RichText::new(m).color(Color32::from_rgb(108, 203, 95)));
                }
                Some(Err(m)) => {
                    ui.label(RichText::new(m).color(Color32::from_rgb(255, 153, 164)));
                }
                None => {
                    let (done, total) = (t.done.load(Relaxed), t.total.load(Relaxed));
                    let part = if total == 0 { 0.0 } else { done as f32 / total as f32 };
                    ui.add(egui::ProgressBar::new(part.min(1.0)).desired_height(6.0));
                    ui.horizontal(|ui| {
                        ui.label(format!("{} / {}", fsops::fmt_capacity(done), fsops::fmt_capacity(total)));
                        if ui.add(button(tr("Cancel transfer", "Übertragung abbrechen"))).clicked() {
                            t.cancel.store(true, Relaxed);
                        }
                    });
                }
            }
        }
    }
}
